//! The part of S3 the second copy needs: put, get, delete and list, each request signed with
//! Signature Version 4. Buckets are named in the path, which every provider and every server at
//! home understands, without a name of its own in the DNS.

use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use hangar_backup_protocol::watch::{CopyError, CopyTarget};
use hmac::{Hmac, KeyInit as _, Mac as _};
use hyper::body::Bytes;
use hyper::header::{HeaderValue, AUTHORIZATION};
use hyper::{Method, Request};
use sha2::{Digest as _, Sha256};
use zeroize::Zeroizing;

use super::Failure;
use crate::clock::{now_ms, Civil};
use crate::outgoing::{Address, Answer, Outgoing, OutgoingError, Site};
use crate::store::copying::Listing;

/// For one request with its body: a chunk over a slow line.
const LIMIT: Duration = Duration::from_secs(5 * 60);
/// A list of 1000 names.
const MAX_LIST_BYTES: usize = 8 * 1024 * 1024;
/// What the server says about an error.
const MAX_ERROR_BYTES: usize = 64 * 1024;
/// Of a list, against a server that never comes to an end. Each name takes 32 bytes, so the longest
/// list, as it grows by doubling, about 540 MB of the 1 GiB the container has; no sweep has its
/// names in memory at the same time (`Store::all_names`). Only a copy with more than 15 million
/// files is longer: at 1 MiB a chunk that is 15 TB, but every small file is a chunk too.
const MAX_LIST_PAGES: u32 = 50_000;
const MAX_LIST_NAMES: usize = 15_000_000;
/// Busy servers ask for patience, and connections break.
const TRIES: u32 = 4;
const FIRST_PAUSE: Duration = Duration::from_millis(500);

pub struct Bucket {
    out: Outgoing,
    address: Address,
    region: String,
    bucket: String,
    /// Empty, or with a slash at the end.
    prefix: String,
    access_key: String,
    secret_key: Zeroizing<String>,
    /// Open connections nobody uses right now.
    sites: Mutex<Vec<Site>>,
}

/// How far a list has come.
#[derive(Default)]
struct Extent {
    pages: u32,
    names: usize,
    token: Option<String>,
}

impl Extent {
    /// Whether another page follows the one with so many names.
    fn go_on(&mut self, names: usize, next: Option<String>) -> Result<bool, Failure> {
        self.pages += 1;
        self.names += names;
        if next.is_none() {
            return Ok(false);
        }
        // The same again would never end.
        if next == self.token {
            let cause = "the server lists the same names again and again";
            return Err(Failure::new(CopyError::Failed, cause));
        }
        if self.pages >= MAX_LIST_PAGES || self.names > MAX_LIST_NAMES {
            let cause = "the list of the server does not end";
            return Err(Failure::new(CopyError::Failed, cause));
        }
        self.token = next;
        Ok(true)
    }
}

impl Bucket {
    /// Says what is wrong with a target. Nothing is asked of the server yet.
    pub fn new(target: &Option<CopyTarget>, out: &Outgoing) -> Result<Self, &'static str> {
        let Some(CopyTarget::S3 {
            endpoint,
            region,
            bucket,
            prefix,
            access_key,
            secret_key,
        }) = target
        else {
            return Err("there is no bucket");
        };
        let made_of = |text: &str, max: usize, also: &str| {
            text.len() <= max
                && text
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || also.as_bytes().contains(&byte))
        };
        let address = Address::parse(endpoint).ok_or("the address")?;
        if address.path != "/" || endpoint.contains('?') {
            return Err("the address goes on after the name of the server");
        }
        if region.is_empty() || !made_of(region, 64, "-_") {
            return Err("the region");
        }
        // `.` and `..` would be another path.
        let is_part = |part: &str| !part.is_empty() && !part.bytes().all(|byte| byte == b'.');
        if bucket.len() < 3 || !made_of(bucket, 63, "-._") || !is_part(bucket) {
            return Err("the name of the bucket");
        }
        if !prefix.is_empty() && !(made_of(prefix, 200, "-._/") && prefix.split('/').all(is_part)) {
            return Err("the subfolder");
        }
        let is_key = |key: &str, max| {
            (1..=max).contains(&key.len())
                && key
                    .bytes()
                    .all(|byte| byte.is_ascii_graphic() && byte != b',')
        };
        if !is_key(access_key, 256) || !is_key(secret_key, 512) {
            return Err("the access data");
        }
        Ok(Self {
            out: out.clone(),
            address,
            region: region.clone(),
            bucket: bucket.clone(),
            prefix: match prefix.as_str() {
                "" => String::new(),
                prefix => format!("{prefix}/"),
            },
            access_key: access_key.clone(),
            secret_key: Zeroizing::new(secret_key.clone()),
            sites: Mutex::default(),
        })
    }

    pub async fn put(&self, path: &str, bytes: Vec<u8>) -> Result<(), Failure> {
        let answer = self
            .ask(Method::PUT, Some(path), &[], bytes.into(), MAX_ERROR_BYTES)
            .await?;
        match answer.status {
            200..=299 => Ok(()),
            _ => Err(refusal(&answer)),
        }
    }

    pub async fn get(&self, path: &str, max_bytes: usize) -> Result<Option<Vec<u8>>, Failure> {
        let answer = self
            .ask(
                Method::GET,
                Some(path),
                &[],
                Bytes::new(),
                max_bytes.max(MAX_ERROR_BYTES),
            )
            .await?;
        match answer.status {
            200 => Ok((answer.body.len() <= max_bytes).then(|| answer.body.to_vec())),
            404 if !says(&answer, "NoSuchBucket") => Ok(None),
            _ => Err(refusal(&answer)),
        }
    }

    pub async fn remove(&self, path: &str) -> Result<(), Failure> {
        let answer = self
            .ask(
                Method::DELETE,
                Some(path),
                &[],
                Bytes::new(),
                MAX_ERROR_BYTES,
            )
            .await?;
        match answer.status {
            200..=299 => Ok(()),
            404 if !says(&answer, "NoSuchBucket") => Ok(()),
            _ => Err(refusal(&answer)),
        }
    }

    pub async fn list(&self) -> Result<Listing, Failure> {
        let mut listing = Listing::default();
        let mut extent = Extent::default();
        loop {
            let (paths, next) = self.names(extent.token.as_deref()).await?;
            for path in &paths {
                listing.add(path);
            }
            if !extent.go_on(paths.len(), next)? {
                return Ok(listing);
            }
        }
    }

    /// Whether nothing of a copy lies there. Other files in the bucket do not matter.
    pub async fn is_empty(&self) -> Result<bool, Failure> {
        let mut extent = Extent::default();
        loop {
            let (paths, next) = self.names(extent.token.as_deref()).await?;
            let mut listing = Listing::default();
            for path in &paths {
                listing.add(path);
            }
            if !listing.is_empty() {
                return Ok(false);
            }
            // Files of somebody else may come first.
            if !extent.go_on(paths.len(), next)? {
                return Ok(true);
            }
        }
    }

    /// Up to 1000 paths below the prefix, and where the next ones begin.
    async fn names(&self, token: Option<&str>) -> Result<(Vec<String>, Option<String>), Failure> {
        let mut query = vec![("list-type", "2")];
        if !self.prefix.is_empty() {
            query.push(("prefix", &self.prefix));
        }
        if let Some(token) = token {
            query.push(("continuation-token", token));
        }
        let answer = self
            .ask(Method::GET, None, &query, Bytes::new(), MAX_LIST_BYTES)
            .await?;
        if answer.status != 200 {
            return Err(refusal(&answer));
        }
        let text = String::from_utf8_lossy(&answer.body);
        let paths = texts(&text, "Key")
            .filter_map(|key| Some(key.strip_prefix(&self.prefix)?.to_owned()))
            .collect();
        let truncated = texts(&text, "IsTruncated").any(|text| text == "true");
        let next = texts(&text, "NextContinuationToken").next();
        match (truncated, next) {
            (false, _) => Ok((paths, None)),
            (true, Some(next)) => Ok((paths, Some(next))),
            // Taken for the end, half of the copy would count as missing.
            (true, None) => {
                let cause = "the server does not say how its list goes on";
                Err(Failure::new(CopyError::Failed, cause))
            }
        }
    }

    /// Sends a request, again when the server is busy or the connection broke. Every one of them
    /// may arrive twice.
    async fn ask(
        &self,
        method: Method,
        path: Option<&str>,
        query: &[(&str, &str)],
        body: Bytes,
        max_answer: usize,
    ) -> Result<Answer, Failure> {
        let mut pause = FIRST_PAUSE;
        for _ in 1..TRIES {
            match self
                .ask_once(&method, path, query, body.clone(), max_answer)
                .await
            {
                Ok(answer) if answer.status == 429 || answer.status >= 500 => {
                    // Waiting makes no room.
                    if refusal(&answer).kind == CopyError::Full {
                        return Ok(answer);
                    }
                }
                Err(failure) if failure.kind == CopyError::Unreachable => {}
                done => return done,
            }
            tokio::time::sleep(pause).await;
            pause *= 4;
        }
        self.ask_once(&method, path, query, body, max_answer).await
    }

    async fn ask_once(
        &self,
        method: &Method,
        path: Option<&str>,
        query: &[(&str, &str)],
        body: Bytes,
        max_answer: usize,
    ) -> Result<Answer, Failure> {
        let request = self.request(method, path, query, body, &Civil::of(now_ms()).compact())?;
        let idle = self
            .sites
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop();
        let mut site = idle.unwrap_or_else(|| self.out.site(self.address.clone()));
        let answer = site.send(request, max_answer, LIMIT).await;
        let answer = answer.map_err(|error| {
            let kind = match error {
                OutgoingError::NoRoots
                | OutgoingError::Forbidden
                | OutgoingError::Unencrypted
                | OutgoingError::TooLong => CopyError::Failed,
                _ => CopyError::Unreachable,
            };
            Failure::new(kind, format!("the bucket: {error}"))
        })?;
        self.sites
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(site);
        Ok(answer)
    }

    /// `path` is one of the copy's own names, so there is nothing in it to encode.
    fn request(
        &self,
        method: &Method,
        path: Option<&str>,
        query: &[(&str, &str)],
        body: Bytes,
        time: &str,
    ) -> Result<Request<Bytes>, Failure> {
        let resource = match path {
            Some(path) => format!("/{}/{}{path}", self.bucket, self.prefix),
            None => format!("/{}", self.bucket),
        };
        let mut query: Vec<_> = query
            .iter()
            .map(|(name, value)| format!("{}={}", encoded(name), encoded(value)))
            .collect();
        query.sort_unstable();
        let query = query.join("&");
        let hash = hex(&Sha256::digest(&body));
        let authorization = self.signature(method, &resource, &query, &hash, time);
        let uri = match query.as_str() {
            "" => resource,
            query => format!("{resource}?{query}"),
        };
        let mut request = Request::new(body);
        *request.method_mut() = method.clone();
        let wrong = |_| Failure::new(CopyError::Failed, "the request to the bucket is not valid");
        *request.uri_mut() = uri.parse().map_err(|_| wrong(()))?;
        let mut authorization = HeaderValue::from_str(&authorization).map_err(|_| wrong(()))?;
        authorization.set_sensitive(true);
        let headers = request.headers_mut();
        headers.insert(AUTHORIZATION, authorization);
        for (name, value) in [
            ("x-amz-content-sha256", hash.as_str()),
            ("x-amz-date", time),
        ] {
            headers.insert(name, HeaderValue::from_str(value).map_err(|_| wrong(()))?);
        }
        Ok(request)
    }

    /// The header `Authorization` of Signature Version 4, over the headers every request has.
    fn signature(
        &self,
        method: &Method,
        resource: &str,
        query: &str,
        hash: &str,
        time: &str,
    ) -> String {
        const SIGNED: &str = "host;x-amz-content-sha256;x-amz-date";
        let host = &self.address.authority;
        let request = format!(
            "{method}\n{resource}\n{query}\n\
             host:{host}\nx-amz-content-sha256:{hash}\nx-amz-date:{time}\n\n{SIGNED}\n{hash}"
        );
        let day = &time[..8];
        let scope = format!("{day}/{}/s3/aws4_request", self.region);
        let to_sign = format!(
            "AWS4-HMAC-SHA256\n{time}\n{scope}\n{}",
            hex(&Sha256::digest(request))
        );
        let first = Zeroizing::new(format!("AWS4{}", self.secret_key.as_str()));
        let mut key = keyed(first.as_bytes(), day);
        for part in [self.region.as_str(), "s3", "aws4_request"] {
            key = keyed(key.as_ref(), part);
        }
        let signature = hex(keyed(key.as_ref(), &to_sign).as_ref());
        format!(
            "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={SIGNED}, Signature={signature}",
            self.access_key
        )
    }
}

fn keyed(key: &[u8], text: &str) -> Zeroizing<[u8; 32]> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC takes a key of any length");
    mac.update(text.as_bytes());
    Zeroizing::new(mac.finalize().into_bytes().into())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// As the signature wants it: everything but letters, digits and `-._~`.
fn encoded(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'-' | b'.' | b'_' | b'~' => char::from(byte).to_string(),
            _ if byte.is_ascii_alphanumeric() => char::from(byte).to_string(),
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

/// The texts of all elements of this name. The answers of S3 are flat, without attributes or
/// comments there.
fn texts<'a>(xml: &'a str, name: &str) -> impl Iterator<Item = String> + 'a {
    let (open, close) = (format!("<{name}>"), format!("</{name}>"));
    let mut rest = xml;
    std::iter::from_fn(move || {
        let start = rest.find(&open)? + open.len();
        let len = rest[start..].find(&close)?;
        let text = &rest[start..start + len];
        rest = &rest[start + len + close.len()..];
        Some(
            text.replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&quot;", "\"")
                .replace("&#34;", "\"")
                .replace("&apos;", "'")
                .replace("&#39;", "'")
                .replace("&#43;", "+")
                .replace("&amp;", "&"),
        )
    })
}

fn says(answer: &Answer, code: &str) -> bool {
    let text = String::from_utf8_lossy(&answer.body);
    let found = texts(&text, "Code").any(|found| found == code);
    found
}

/// Only the status goes into the log: the text of an answer may repeat what was sent.
fn refusal(answer: &Answer) -> Failure {
    let full = ["QuotaExceeded", "XMinioStorageFull", "StorageFull"]
        .iter()
        .any(|code| says(answer, code));
    let kind = match answer.status {
        _ if full => CopyError::Full,
        507 => CopyError::Full,
        // Also a bucket that is not there or in another region.
        300..=399 | 401 | 403 | 404 => CopyError::Refused,
        408 | 429 | 500..=599 => CopyError::Unreachable,
        _ => CopyError::Failed,
    };
    Failure::new(
        kind,
        format!("the bucket answered with status {}", answer.status),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(change: impl FnOnce(&mut [String; 6])) -> Option<CopyTarget> {
        let mut parts = [
            "https://examplebucket.s3.amazonaws.com",
            "us-east-1",
            "bucket",
            "",
            "AKIAIOSFODNN7EXAMPLE",
            "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
        ]
        .map(str::to_owned);
        change(&mut parts);
        let [endpoint, region, bucket, prefix, access_key, secret_key] = parts;
        Some(CopyTarget::S3 {
            endpoint,
            region,
            bucket,
            prefix,
            access_key,
            secret_key,
        })
    }

    /// The examples of Amazon's own documentation.
    #[test]
    fn requests_are_signed_as_amazon_does() {
        let bucket = Bucket::new(&target(|_| {}), &Outgoing::default()).unwrap();
        let nothing = hex(&Sha256::digest(b""));
        for (query, signature) in [
            (
                "lifecycle=",
                "fea454ca298b7da1c68078a5d1bdbfbbe0d65c699e0f91ac7a200a0136783543",
            ),
            (
                "max-keys=2&prefix=J",
                "34b48302e7b5fa45bde8084f4b7868a86f0a534bc59db6670ed5711ef69dc6f7",
            ),
        ] {
            let signed = bucket.signature(&Method::GET, "/", query, &nothing, "20130524T000000Z");
            assert_eq!(
                signed,
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20130524/us-east-1/s3/\
                     aws4_request, SignedHeaders=host;x-amz-content-sha256;x-amz-date, \
                     Signature={signature}"
                )
            );
        }
    }

    #[test]
    fn a_target_is_valid_or_says_what_is_wrong() {
        let valid = |change: fn(&mut [String; 6])| {
            Bucket::new(&target(change), &Outgoing::default()).map(drop)
        };
        assert!(valid(|_| {}).is_ok());
        assert!(valid(|parts| parts[0] = "http://10.0.0.2:9000/".into()).is_ok());
        assert!(valid(|parts| parts[3] = "backup/of.home".into()).is_ok());
        for wrong in [
            (|parts| parts[0] = "nas".into()) as fn(&mut [String; 6]),
            |parts| parts[0] = "https://nas/path".into(),
            |parts| parts[0] = "https://nas/?x".into(),
            |parts| parts[1] = String::new(),
            |parts| parts[1] = "a/b".into(),
            |parts| parts[2] = "..".into(),
            |parts| parts[2] = "...".into(),
            |parts| parts[2] = "a/b".into(),
            |parts| parts[3] = "/a".into(),
            |parts| parts[3] = "a/".into(),
            |parts| parts[3] = "a/../b".into(),
            |parts| parts[3] = "a b".into(),
            |parts| parts[4] = String::new(),
            |parts| parts[4] = "a\r\nb".into(),
            |parts| parts[5] = String::new(),
        ] {
            assert!(valid(wrong).is_err());
        }
    }

    #[test]
    fn a_list_without_end_ends() {
        let mut extent = Extent::default();
        assert!(extent.go_on(1000, Some("a".into())).unwrap());
        assert!(extent.go_on(1000, Some("a".into())).is_err(), "in a circle");
        let mut extent = Extent::default();
        let pages = (0..).take_while(|n: &u32| extent.go_on(0, Some(n.to_string())).is_ok());
        assert_eq!(pages.count(), 49_999, "empty pages");
        let mut extent = Extent::default();
        let pages = (0..).take_while(|n: &u32| extent.go_on(1000, Some(n.to_string())).is_ok());
        assert_eq!(pages.count(), 15_000);
        assert!(!Extent::default().go_on(3, None).unwrap());
    }

    #[test]
    fn answers_are_read_and_queries_encoded() {
        let xml = "<R><IsTruncated>true</IsTruncated><Contents><Key>a&amp;lt;</Key></Contents>\
                   <Contents><Key>b</Key></Contents><Key>cut";
        assert_eq!(texts(xml, "Key").collect::<Vec<_>>(), ["a&lt;", "b"]);
        assert_eq!(encoded("a/b+c=~ü"), "a%2Fb%2Bc%3D~%C3%BC");
    }
}
