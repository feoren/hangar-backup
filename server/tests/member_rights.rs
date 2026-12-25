//! What a member may see and do: every route, nothing of the devices of others, restores only to
//! certain places, and an end to all of it as soon as the right is gone.

use hangar_backup_protocol::agent::{Command, CommandResult};
use hangar_backup_protocol::{BackupKind, RunState, Trigger};
use hangar_backup_server::store::{NewRun, Store};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;

mod common;
use common::backups::{end, file, folder, put, start};
use common::people::MEMBER_PASSWORD;
use common::*;

/// The routes as the server has them.
const ROUTES: &str = include_str!("../src/http/admin/mod.rs");

/// For whoever is not signed in.
const PUBLIC: [&str; 7] = [
    "GET /health",
    "GET /session",
    "POST /setup",
    "POST /login",
    "POST /join",
    "POST /passkeys/challenge",
    "POST /passkeys/login",
];

/// Goes by a ticket of the admin and the cookie of that session: `tests/exports.rs`.
const WITH_TICKET: [&str; 1] = ["GET /exports/{ticket}"];

/// Open to members without naming anything.
const OPEN: [&str; 15] = [
    "POST /logout",
    "POST /tickets",
    "POST /password",
    "GET /overview",
    "GET /devices",
    "GET /jobs",
    "GET /runs",
    "GET /second-factor",
    "POST /second-factor/begin",
    "POST /second-factor/confirm",
    "POST /second-factor/disable",
    "GET /restores",
    "GET /passkeys",
    "POST /passkeys",
    "POST /passkeys/begin",
];

/// Open to members for what is theirs, with a query that is in order. What the id names comes first.
const OPEN_WITH_ID: [(&str, Id, &str); 14] = [
    ("GET /runs/{id}", Id::Run, ""),
    ("GET /snapshots/{id}/entries", Id::Run, ""),
    ("GET /snapshots/{id}/search", Id::Run, "?q=txt"),
    (
        "GET /snapshots/{id}/file",
        Id::Run,
        "?path=/home/me/00000.txt",
    ),
    ("GET /snapshots/{id}/changes", Id::Run, "?since=1"),
    (
        "GET /snapshots/{id}/preview",
        Id::Run,
        "?path=/home/me/00000.txt",
    ),
    ("GET /snapshots/{id}/zip", Id::Run, ""),
    ("POST /snapshots/{id}/restore", Id::Run, ""),
    ("GET /devices/{id}/search", Id::Device, "?q=txt"),
    (
        "GET /devices/{id}/versions",
        Id::Device,
        "?path=/home/me/00000.txt",
    ),
    ("GET /restores/{id}", Id::Command, ""),
    ("GET /commands/{id}", Id::Command, ""),
    ("POST /commands/{id}/cancel", Id::Command, ""),
    // Those of others: `tests/passkeys.rs`.
    ("DELETE /passkeys/{id}", Id::Run, ""),
];

/// Everything else, for the admin alone. A new route goes into one of these lists on purpose.
const CLOSED: [&str; 81] = [
    "POST /recovery-key",
    "POST /recovery-key/saved",
    "GET /statistics",
    "POST /retention/resume",
    "PATCH /devices/{id}",
    "DELETE /devices/{id}",
    "POST /enrollments",
    "GET /downloads",
    "POST /installers/{target}",
    "POST /devices/{id}/browse",
    "POST /devices/{id}/disks",
    "POST /devices/{id}/measure",
    "POST /devices/{id}/cover",
    "POST /devices/{id}/rescue",
    "DELETE /devices/{id}/rescue",
    "POST /devices/{id}/jobs",
    "PUT /jobs/{id}",
    "DELETE /jobs/{id}",
    "POST /jobs/{id}/run",
    "POST /jobs/{id}/trial",
    "GET /jobs/{id}/large",
    "GET /trials",
    "PUT /trials",
    "POST /devices/{id}/move",
    "POST /runs/{id}/cancel",
    "GET /notices",
    "PUT /notices",
    "POST /notices/test",
    "POST /notices/weekly/test",
    "GET /check",
    "PUT /check",
    "POST /check/start",
    "GET /copy",
    "PUT /copy",
    "POST /copy/prepare",
    "POST /copy/start",
    "GET /statistics/storage",
    "POST /alarms/{id}/dismiss",
    "PUT /devices/{id}/limits",
    "PUT /devices/{id}/pause",
    "DELETE /devices/{id}/pause",
    "PUT /devices/{id}/wake",
    "PUT /devices/{id}/quota",
    "POST /devices/{id}/update",
    "POST /devices/{id}/hooks",
    "GET /devices/{id}/suggestions",
    "POST /devices/{id}/suggestions",
    "PUT /devices/{id}/suggestions/hidden",
    "POST /snapshots/delete",
    "PUT /snapshots/{id}/keep",
    "DELETE /snapshots/{id}/keep",
    "DELETE /snapshots/{id}",
    "POST /snapshots/{id}/restore-image",
    "GET /snapshots/{id}/image/partitions",
    "GET /snapshots/{id}/image/entries",
    "GET /snapshots/{id}/image/file",
    "GET /snapshots/{id}/image/zip",
    "POST /snapshots/{id}/shares",
    "POST /snapshots/{id}/exports",
    "GET /shares",
    "DELETE /shares/{id}",
    "GET /members",
    "POST /members",
    "PUT /members/{id}",
    "DELETE /members/{id}",
    "POST /members/{id}/invite",
    "PUT /members/{id}/locked",
    "POST /members/{id}/second-factor/disable",
    "GET /activity",
    "GET /drill",
    "PUT /drill",
    "POST /drill/steps",
    "POST /drill/key",
    "POST /concerns/{id}/dismiss",
    "GET /server-update",
    "PUT /server-update",
    "PUT /devices/{id}/look",
    "GET /lock",
    "PUT /lock",
    "DELETE /lock/lowering",
    "DELETE /devices/{id}/access",
];

#[derive(Clone, Copy)]
enum Id {
    Run,
    Device,
    Command,
}

/// `GET /path` for each route in the text of the router.
fn routes() -> Vec<String> {
    let mut found = Vec::new();
    for route in ROUTES.split(".route(").skip(1) {
        let mut parts = route.splitn(3, '"');
        let (path, handlers) = (parts.nth(1).unwrap(), parts.next().unwrap());
        // As far as the bracket of `.route(`.
        let mut depth = 1;
        let ends = handlers.char_indices().find(|(_, letter)| {
            depth += match letter {
                '(' => 1,
                ')' => -1,
                _ => 0,
            };
            depth == 0
        });
        let handlers = &handlers[..ends.unwrap().0];
        let before = found.len();
        for method in ["get", "post", "put", "patch", "delete"] {
            let call = format!("{method}(");
            let calls = handlers.match_indices(&call).filter(|(at, _)| {
                !handlers[..*at].ends_with(|letter: char| letter.is_alphanumeric() || letter == '_')
            });
            for _ in calls {
                found.push(format!("{} {path}", method.to_uppercase()));
            }
        }
        assert!(found.len() > before, "no method known in {handlers}");
    }
    found
}

/// Every other service on the host gets the cookie too, as cookies know no ports.
#[tokio::test]
async fn no_route_opens_with_the_cookie_alone() {
    let setup = Setup::new("cookie-alone").await;
    let server = &setup.server;
    let cookie = cookie_alone(&setup.admin);
    let token_of_another = cookie_alone(&setup.anna);
    let ways = [
        cookie.to_owned(),
        // The secret alone, and the two of different sessions.
        with_secret("none=1", secret_of(&setup.admin)),
        with_secret(cookie, secret_of(&setup.anna)),
        with_secret(token_of_another, secret_of(&setup.admin)),
        with_secret(cookie, ""),
        with_secret(cookie, "nonsense"),
        with_secret(cookie, token_of(&setup.admin)),
    ];
    let closed: Vec<String> = routes()
        .into_iter()
        .filter(|route| !PUBLIC.contains(&route.as_str()))
        .collect();
    let known = OPEN.len() + OPEN_WITH_ID.len() + CLOSED.len() + WITH_TICKET.len();
    assert_eq!(closed.len(), known);
    for route in closed {
        let (method, path) = route.split_once(' ').unwrap();
        let path = path.replace("{id}", "1").replace("{target}", "1");
        for way in &ways {
            // Signing out goes by the secret alone, so that it works without the cookie too:
            // `signing_out_needs_no_cookie_and_leaves_that_of_somebody_else`.
            let secrets = [&setup.admin, &setup.anna].map(|who| secret_of(who));
            let is_real = secrets.iter().any(|secret| way.ends_with(secret));
            if route == "POST /logout" && is_real {
                continue;
            }
            for path in [&path, &format!("{path}?ticket=nonsense")] {
                let refused = server.web(method, path, way, Value::Null).await;
                let answer = (refused.status, refused.code());
                assert_eq!(answer, (401, "signed_out"), "{route}");
                if method == "GET" {
                    let head = server.web("HEAD", path, way, Value::Null).await;
                    let answer = (head.status, head.header("x-error-code"));
                    assert_eq!(answer, (401, Some("signed_out")), "HEAD {route}");
                }
            }
        }
    }
    for way in &ways {
        let session = server.get("/session", way).await.body;
        assert_eq!(session["state"], "signed_out");
        assert_eq!(session["server_version"], Value::Null);
    }
    assert_eq!(server.session_state(&setup.admin).await, "signed_in");
    setup.server.stop().await;
}

/// The browser loads downloads, pictures and PDFs without the header of the page.
#[tokio::test]
async fn a_ticket_opens_one_address_once_for_the_browser_with_the_cookie() {
    let setup = Setup::new("tickets").await;
    let server = &setup.server;
    let own = setup.own_backups[1];
    let anna = cookie_alone(&setup.anna);
    let issue = async |who: &str, address: &str| {
        let body = json!({ "address": address });
        server.post("/tickets", who, body).await
    };
    let ticketed = async |who: &str, address: &str| {
        let answer = issue(who, address).await;
        assert_eq!(answer.status, 200, "{}", answer.text);
        let ticket = answer.body["ticket"].as_str().unwrap();
        let sign = if address.contains('?') { '&' } else { '?' };
        format!("{address}{sign}ticket={ticket}")
    };
    let file = format!("/snapshots/{own}/file?path=/home/me/00001.txt");
    let zip = format!("/snapshots/{own}/zip");
    let preview = format!("/snapshots/{own}/preview?path=/home/me/00001.txt");
    for address in [&file, &preview, &zip] {
        let there = ticketed(&setup.anna, address).await;
        let headers = format!("Cookie: other=1; {anna}\r\nRange: bytes=1-\r\n");
        // Looking first takes the header of the page, and uses nothing up.
        let path = format!("/api/v1{there}");
        assert_eq!(server.raw("HEAD", &path, &headers, "").await.status, 401);
        let loaded = server.raw("GET", &path, &headers, "").await;
        assert_eq!(loaded.status, 200, "{address}: {}", loaded.text);
        assert_eq!(loaded.header("referrer-policy"), Some("no-referrer"));
        assert_eq!(loaded.header("cache-control"), Some("no-store"));
        if address == &file {
            assert_eq!(loaded.text, "two");
        }
        let again = server.raw("GET", &path, &headers, "").await;
        assert_eq!((again.status, again.code()), (401, "signed_out"));
    }

    // Not without the cookie, with that of somebody else, or for anything else.
    for who in ["none=1", cookie_alone(&setup.admin)] {
        let there = ticketed(&setup.anna, &file).await;
        assert_eq!(server.get(&there, who).await.status, 401, "{who}");
    }
    let there = ticketed(&setup.anna, &file).await;
    let elsewhere = there.replace("00001", "00000");
    assert_eq!(server.get(&elsewhere, anna).await.status, 401);
    let there = ticketed(&setup.anna, &file).await;
    assert_eq!(server.get(&format!("{there}&a=1"), anna).await.status, 401);
    for address in ["", "/devices", "/snapshots/1/entries", "/recovery-key"] {
        let refused = issue(&setup.admin, address).await;
        assert_eq!(
            (refused.status, refused.code()),
            (422, "query"),
            "{address}"
        );
    }

    // It gives nobody more than the session does.
    let foreign = format!("/snapshots/{}/zip", setup.other_backups[0]);
    let there = ticketed(&setup.anna, &foreign).await;
    assert_eq!(server.get(&there, anna).await.code(), "not_found");
    for what in ["file?partition=1&path=/a", "zip?partition=1"] {
        let image = format!("/snapshots/{own}/image/{what}");
        let there = ticketed(&setup.anna, &image).await;
        assert_eq!(server.get(&there, anna).await.code(), "admin_only");
        let there = ticketed(&setup.admin, &image).await;
        let answer = server.get(&there, cookie_alone(&setup.admin)).await;
        assert_eq!(answer.code(), "not_image");
    }
    let there = ticketed(&setup.anna, &file).await;
    let out = server.post("/logout", &setup.anna, Value::Null).await;
    assert_eq!(out.status, 204);
    assert_eq!(server.get(&there, anna).await.status, 401);
    setup.server.stop().await;
}

struct Device {
    id: i64,
    token: String,
    job: NewRun,
}

/// Two devices of which Anna is given the first, each with a job and two backups.
struct Setup {
    server: Server,
    admin: String,
    anna: String,
    anna_id: i64,
    own: Device,
    other: Device,
    own_backups: [i64; 2],
    other_backups: [i64; 2],
}

const FEATURES: &str = "keep_both,moved,no_links,hooks";

async fn device(server: &Server, admin: &str, name: &str, path: &str) -> Device {
    let body = enrollment(&server.invite(admin).await.code);
    let enrolled = server.agent("POST", "/enroll", "", body).await.body;
    let id = enrolled["device_id"].as_i64().unwrap();
    let pool = server.app.store.pool();
    sqlx::query("UPDATE devices SET name = ?, features = ? WHERE id = ?")
        .bind(name)
        .bind(FEATURES)
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    let settings = json!({
        "name": format!("Job of {name}"), "enabled": true, "paths": [path], "excludes": [],
        "schedules": [], "retention": { "keep_last": null, "keep_days": null },
        "hooks": { "before": format!("stop-{name}.sh"), "after": null }
    });
    let answer = server
        .post(&format!("/devices/{id}/jobs"), admin, settings)
        .await;
    let job = match answer.status {
        200 => answer.body["id"].as_i64().unwrap(),
        _ => panic!("{}", answer.text),
    };
    Device {
        id,
        token: enrolled["token"].as_str().unwrap().to_owned(),
        job: NewRun {
            device: id,
            job,
            kind: BackupKind::Full,
            trigger: Trigger::Manual,
        },
    }
}

/// One file for each content, in the only folder the job backs up.
async fn back_up(store: &Store, job: NewRun, path: &str, contents: &[&[u8]]) -> i64 {
    let run = start(store, job).await;
    let mut entries = vec![folder(path)];
    for (index, content) in contents.iter().enumerate() {
        put(store, run, content).await.unwrap();
        entries.push(file(&format!("{path}/{index:05}.txt"), &[content]));
    }
    store.put_page(run, 0, entries).await.unwrap();
    store
        .finish_run(run, end(RunState::Succeeded, 1))
        .await
        .unwrap();
    run.run
}

fn restore(device: Option<i64>, target: Value, existing: &str) -> Value {
    json!({ "device_id": device, "paths": [], "target": target, "existing": existing })
}

fn original() -> Value {
    json!({ "type": "original" })
}

fn into(path: &str) -> Value {
    json!({ "type": "folder", "path": path })
}

impl Setup {
    async fn new(test: &str) -> Self {
        let server = Server::start(test).await;
        let admin = server.set_up().await;
        let own = device(&server, &admin, "Annas", "/home/me").await;
        let other = device(&server, &admin, "Foreign", "/srv").await;
        let store = &server.app.store;
        let own_backups = [
            back_up(store, own.job, "/home/me", &[b"one"]).await,
            back_up(store, own.job, "/home/me", &[b"one", b"two"]).await,
        ];
        let other_backups = [
            back_up(store, other.job, "/srv", &[b"secret"]).await,
            back_up(store, other.job, "/srv", &[b"secret", b"more"]).await,
        ];
        let (anna_id, anna) = server.member(&admin, "Anna", &[own.id]).await;
        Self {
            server,
            admin,
            anna,
            anna_id,
            own,
            other,
            own_backups,
            other_backups,
        }
    }

    async fn get(&self, path: &str) -> Answer {
        self.server.get(path, &self.anna).await
    }

    async fn order(&self, cookie: &str, snapshot: i64, request: Value) -> Answer {
        let path = format!("/snapshots/{snapshot}/restore");
        self.server.post(&path, cookie, request).await
    }

    async fn give(&self, devices: &[i64]) {
        let body = json!({ "name": "Anna", "devices": devices, "password": PASSWORD });
        let path = format!("/members/{}", self.anna_id);
        let answer = self.server.web("PUT", &path, &self.admin, body).await;
        assert_eq!(answer.status, 204);
    }

    /// The commands a device takes.
    async fn poll(&self, device: &Device) -> Vec<Value> {
        let path = format!("/poll?revision=99&agent_version=1&features={FEATURES}");
        let answer = self.server.agent("GET", &path, &device.token, Value::Null);
        answer.await.body["commands"].as_array().unwrap().clone()
    }

    async fn state(&self, order: &Value) -> Value {
        let path = format!("/commands/{order}");
        let answer = self.server.get(&path, &self.admin).await;
        answer.body["result"]["result"].clone()
    }
}

#[tokio::test]
async fn every_route_is_open_or_closed_to_members() {
    let mut known: Vec<String> = PUBLIC
        .iter()
        .chain(&OPEN)
        .chain(&CLOSED)
        .chain(&WITH_TICKET)
        .map(|route| (*route).to_owned())
        .chain(OPEN_WITH_ID.iter().map(|(route, ..)| (*route).to_owned()))
        .collect();
    let mut there = routes();
    known.sort_unstable();
    there.sort_unstable();
    assert_eq!(there, known, "decide whether members may use a new route");

    let setup = Setup::new("routes").await;
    let server = &setup.server;
    // What the admin ordered is not Anna's, though it is about her device.
    let snapshot = setup.own_backups[0];
    let order = restore(None, original(), "keep");
    let command = setup.order(&setup.admin, snapshot, order.clone()).await;
    let command = command.body["id"].as_i64().unwrap();

    for route in CLOSED {
        let (method, path) = route.split_once(' ').unwrap();
        // One that exists and is hers, one of others, none, and what is no id at all.
        for id in ["1", "2", "9999", "x"] {
            let path = path.replace("{id}", id).replace("{target}", id);
            // Before anything of the request is looked at: neither body is in order.
            for body in [Value::Null, json!({ "nonsense": 1 })] {
                let refused = server.web(method, &path, &setup.anna, body).await;
                let answer = (refused.status, refused.code());
                assert_eq!(answer, (403, "admin_only"), "{route} {id}");
            }
            // Every GET answers HEAD as well.
            if method == "GET" {
                let head = server.web("HEAD", &path, &setup.anna, Value::Null).await;
                let answer = (head.status, head.header("x-error-code"));
                assert_eq!(answer, (403, Some("admin_only")), "HEAD {route} {id}");
            }
            let stranger = server.web(method, &path, "", Value::Null).await;
            assert_eq!(stranger.status, 401, "{route}");
        }
    }
    for (route, kind, query) in OPEN_WITH_ID {
        let (method, path) = route.split_once(' ').unwrap();
        let foreign = match kind {
            Id::Run => setup.other_backups[1],
            Id::Device => setup.other.id,
            Id::Command => command,
        };
        let ask = async |cookie: &str, id: i64| {
            let path = format!("{}{query}", path.replace("{id}", &id.to_string()));
            server.web(method, &path, cookie, order.clone()).await
        };
        let theirs = ask(&setup.anna, foreign).await;
        let none = ask(&setup.anna, 9999).await;
        assert_eq!(
            (theirs.status, theirs.code()),
            (404, "not_found"),
            "{route}"
        );
        // Beside the id that was asked for, nothing differs.
        let theirs = theirs.text.replace(&foreign.to_string(), "9999");
        assert_eq!((none.status, none.text), (404, theirs), "{route}");
        assert_eq!(ask("", 9999).await.status, 401, "{route}");
        if method == "GET" {
            let path = format!("{}{query}", path.replace("{id}", &foreign.to_string()));
            for (cookie, status, code) in [
                (setup.anna.as_str(), 404, "not_found"),
                ("", 401, "signed_out"),
            ] {
                let head = server.web("HEAD", &path, cookie, Value::Null).await;
                let answer = (head.status, head.header("x-error-code"));
                assert_eq!(answer, (status, Some(code)), "HEAD {route}");
            }
        }
    }
    for route in OPEN {
        let (method, path) = route.split_once(' ').unwrap();
        let stranger = server.web(method, path, "", Value::Null).await;
        assert_eq!(stranger.status, 401, "{route}");
        if method == "GET" {
            assert_eq!(setup.get(path).await.status, 200, "{route}");
        }
    }
    // Nothing of all that did anything.
    assert_eq!(setup.state(&json!(command)).await, Value::Null);
    setup.server.stop().await;
}

#[tokio::test]
async fn a_member_sees_what_is_given_and_no_trace_of_the_rest() {
    let setup = Setup::new("scope").await;
    let server = &setup.server;
    // Something of each kind goes on at the other device: a run, an order to back up, a restore.
    start(&server.app.store, setup.other.job).await;
    let run = format!("/jobs/{}/run", setup.own.job.job);
    let ordered = server
        .post(&run, &setup.admin, json!({ "kind": "full" }))
        .await;
    assert_eq!(ordered.status, 200, "{}", ordered.text);
    let order = restore(None, original(), "keep");
    setup
        .order(&setup.admin, setup.other_backups[0], order)
        .await;

    let overview = setup.get("/overview").await.body;
    assert_eq!(overview["snapshots"], 2);
    for hidden in ["stored_bytes", "free_bytes", "sweep_blocked"] {
        assert_eq!(overview[hidden], Value::Null, "{hidden}");
    }
    assert_eq!(overview["retention_held"], false);
    assert_eq!(overview["alarms"], json!([]));
    assert_eq!(overview["running"], json!([]));
    assert_eq!(overview["waiting"].as_array().unwrap().len(), 1);
    assert_eq!(overview["latest"].as_array().unwrap().len(), 1);
    assert_eq!(overview["history"].as_array().unwrap().len(), 2);

    let devices = setup.get("/devices").await.body;
    assert_eq!(devices.as_array().unwrap().len(), 1);
    assert_eq!(devices[0]["can_no_links"], true);
    let jobs = setup.get("/jobs").await.body;
    assert_eq!(jobs.as_array().unwrap().len(), 1);
    assert_eq!(jobs[0]["hooks"], Value::Null);
    let all = server.get("/jobs", &setup.admin).await.body;
    assert_eq!(all[0]["hooks"]["before"], "stop-Annas.sh");
    let runs = setup.get("/runs").await.body;
    assert_eq!(runs.as_array().unwrap().len(), 2);
    for filter in ["device_id", "job_id"] {
        for (own, foreign) in [match filter {
            "device_id" => (setup.own.id, setup.other.id),
            _ => (setup.own.job.job, setup.other.job.job),
        }] {
            let found = setup.get(&format!("/runs?{filter}={own}")).await.body;
            assert_eq!(found.as_array().unwrap().len(), 2, "{filter}");
            for none in [foreign, 9999] {
                let found = setup.get(&format!("/runs?{filter}={none}")).await;
                assert_eq!((found.status, found.body), (200, json!([])), "{filter}");
            }
        }
    }
    let complete = setup.get("/runs?result=complete").await.body;
    assert_eq!(complete.as_array().unwrap().len(), 2);
    assert_eq!(setup.get("/runs?result=trouble").await.body, json!([]));
    assert_eq!(setup.get("/restores").await.body, json!([]));
    for path in ["/overview", "/devices", "/jobs", "/runs", "/restores"] {
        let text = setup.get(path).await.text;
        assert!(!text.contains("Foreign"), "{path}: {text}");
        assert!(!text.contains("stop-"), "{path}: {text}");
    }

    let [first, second] = setup.own_backups;
    let base = format!("/snapshots/{second}");
    for path in [
        format!("{base}/entries?path=/home/me"),
        format!("{base}/search?q=0000"),
        format!("{base}/changes?since={first}"),
        format!("{base}/file?path=/home/me/00001.txt"),
        format!("{base}/preview?path=/home/me/00001.txt"),
        format!("{base}/zip"),
        format!("/runs/{second}"),
        format!("/devices/{}/search?q=0000", setup.own.id),
        format!("/devices/{}/versions?path=/home/me/00001.txt", setup.own.id),
    ] {
        assert_eq!(setup.get(&path).await.status, 200, "{path}");
    }
    // The backup to compare with is looked at as well.
    let since = async |since| setup.get(&format!("{base}/changes?since={since}")).await;
    let foreign = setup.other_backups[0];
    let (theirs, none) = (since(foreign).await, since(9999).await);
    let told = theirs.text.replace(&foreign.to_string(), "9999");
    assert_eq!((theirs.status, told), (404, none.text));

    // With the device goes everything of it.
    setup.give(&[]).await;
    assert_eq!(setup.get("/overview").await.body["snapshots"], 0);
    assert_eq!(setup.get(&format!("{base}/entries")).await.status, 404);
    assert_eq!(setup.get("/runs").await.body, json!([]));
    setup.server.stop().await;
}

#[tokio::test]
async fn a_place_in_a_search_belongs_to_whoever_searches() {
    let setup = Setup::new("search-places").await;
    let store = &setup.server.app.store;
    let run = start(store, setup.own.job).await;
    put(store, run, b"x").await.unwrap();
    let mut entries = vec![folder("/home/me")];
    entries.extend((0..450).map(|number| file(&format!("/home/me/n{number:05}"), &[b"x"])));
    store.put_page(run, 0, entries).await.unwrap();
    let done = end(RunState::Succeeded, 1);
    store.finish_run(run, done).await.unwrap();
    let search = |cookie: &str, cursor: &str| {
        let path = format!("/devices/{}/search?q=n0&cursor={cursor}", setup.own.id);
        let (server, cookie) = (&setup.server, cookie.to_owned());
        async move { server.get(&path, &cookie).await }
    };
    let begin = format!("/devices/{}/search?q=n0", setup.own.id);
    let begin = setup.server.get(&begin, &setup.admin).await.body;
    let cursor = begin["next"].as_str().unwrap();
    let count = |answer: &Answer| answer.body["found"].as_array().unwrap().len();
    // Her use of it takes nothing away from the search it came from.
    assert_eq!(search(&setup.anna, cursor).await.status, 200);
    assert_eq!(count(&search(&setup.admin, cursor).await), 200);
    setup.server.stop().await;
}

#[tokio::test]
async fn a_member_does_not_read_which_programs_run() {
    let setup = Setup::new("programs").await;
    let store = &setup.server.app.store;
    let named = "stop-Annas.sh";
    let warning = |path: &str, message: String, code: Option<&str>| {
        json!({
            "path": path, "message": message,
            "reason": code.map(|code| json!({ "code": code, "detail": named }))
        })
    };
    let reports = [
        json!({ "message": format!("{named} ended with 3"), "reason": null, "warnings": [] }),
        json!({
            "message": "it failed", "warnings": [],
            "reason": { "code": "hook_after_owed", "detail": named }
        }),
        json!({ "message": null, "reason": null, "warnings": [
            warning(&format!("/etc/hooks/{named}"), "did not start".into(), Some("hook_after_failed")),
            warning("", format!("{named}: no such file"), None),
            warning("/home/me/a", "in use".into(), None),
        ]}),
    ];
    for (number, mut report) in reports.into_iter().enumerate() {
        let run = start(store, setup.own.job).await;
        store
            .put_page(run, 0, vec![folder("/home/me")])
            .await
            .unwrap();
        report["state"] = "warnings".into();
        report["pages"] = 1.into();
        report["stats"] = serde_json::to_value(end(RunState::Warnings, 1).stats).unwrap();
        store
            .finish_run(run, serde_json::from_value(report).unwrap())
            .await
            .unwrap();
        let path = format!("/runs/{}", run.run);
        let told = setup.get(&path).await;
        assert_eq!(told.status, 200);
        assert!(!told.text.contains("stop-"), "{number}: {}", told.text);
        let whole = setup.server.get(&path, &setup.admin).await;
        assert!(whole.text.contains(named), "{number}");
        if number == 2 {
            let warnings = told.body["warnings"].as_array().unwrap();
            assert_eq!(warnings.len(), 3);
            assert_eq!(warnings[2]["path"], "/home/me/a");
            assert_eq!(warnings[2]["message"], "in use");
        }
    }
    setup.server.stop().await;
}

#[tokio::test]
async fn a_member_restores_only_to_certain_places() {
    let setup = Setup::new("restore-places").await;
    let snapshot = setup.own_backups[1];
    let refused = [
        (into("/home/me"), "overwrite"),
        (into("/home/me/new"), "overwrite"),
        (into("/home"), "keep"),
        (into("/home/mee"), "keep"),
        (into("/home/ME"), "keep"),
        (into("/home/me/../you"), "keep"),
        (into("/etc"), "keep_both"),
        (into("/srv"), "keep"),
        (into("home/me"), "keep"),
    ];
    for (target, existing) in refused {
        let answer = setup
            .order(
                &setup.anna,
                snapshot,
                restore(None, target.clone(), existing),
            )
            .await;
        assert_eq!(
            (answer.status, answer.code()),
            (422, "target"),
            "{target} {existing}"
        );
    }
    let moved = json!({ "type": "moved", "folders": [["/home/me", "/home/me/new"]] });
    let answer = setup
        .order(&setup.anna, snapshot, restore(None, moved, "keep"))
        .await;
    assert_eq!(answer.status, 422);
    assert_eq!(setup.poll(&setup.own).await.len(), 0);

    let mut orders = Vec::new();
    for (target, existing) in [
        (original(), "overwrite"),
        (original(), "keep"),
        (into("/home/me"), "keep"),
        (into("/home/me/new/deep"), "keep_both"),
    ] {
        let request = restore(Some(setup.own.id), target, existing);
        let answer = setup.order(&setup.anna, snapshot, request).await;
        assert_eq!(answer.status, 200, "{}", answer.text);
        orders.push(answer.body["id"].clone());
    }
    let handed = setup.poll(&setup.own).await;
    assert_eq!(handed.len(), 4);
    assert!(handed.iter().all(|command| command["no_links"] == true));
    let listed = setup.get("/restores").await.body;
    assert_eq!(listed.as_array().unwrap().len(), 4);
    for order in &orders {
        assert_eq!(setup.get(&format!("/commands/{order}")).await.status, 200);
    }

    // Another device never is one, whatever folder of it: below the folder the path from the backup
    // is kept, so its user could put a file of their own choice in any place of the other one.
    let to_other = |target| restore(Some(setup.other.id), target, "keep");
    for id in [setup.other.id, 9999] {
        let request = restore(Some(id), into("/srv"), "keep");
        let answer = setup.order(&setup.anna, snapshot, request).await;
        assert_eq!((answer.status, answer.code()), (404, "not_found"), "{id}");
    }
    setup.give(&[setup.own.id, setup.other.id]).await;
    for target in [
        original(),
        into("/home/me"),
        into("/srv"),
        into("/srv/new"),
        into("/"),
    ] {
        let answer = setup
            .order(&setup.anna, snapshot, to_other(target.clone()))
            .await;
        assert_eq!((answer.status, answer.code()), (422, "target"), "{target}");
    }

    // A job of everything opens no folder of the system.
    let settings = json!({
        "name": "All", "enabled": true, "paths": ["/"], "excludes": [], "schedules": [],
        "retention": { "keep_last": null, "keep_days": null }
    });
    let path = format!("/devices/{}/jobs", setup.own.id);
    let all = setup.server.post(&path, &setup.admin, settings).await;
    assert_eq!(all.status, 200, "{}", all.text);
    for (folder, status) in [("/etc", 422), ("/usr/lib/x", 422), ("/elsewhere", 200)] {
        let request = restore(None, into(folder), "keep");
        let answer = setup.order(&setup.anna, snapshot, request).await;
        assert_eq!(answer.status, status, "{folder}");
    }
    let path = format!("/jobs/{}", all.body["id"]);
    let gone = setup.server.web("DELETE", &path, &setup.admin, Value::Null);
    assert_eq!(gone.await.status, 204);

    // An image of the disk opens no folder.
    let settings = json!({
        "name": "Data", "enabled": true, "paths": ["/data"], "excludes": [], "schedules": [],
        "retention": { "keep_last": null, "keep_days": null }
    });
    let path = format!("/devices/{}/jobs", setup.own.id);
    let job = setup.server.post(&path, &setup.admin, settings).await.body["id"].as_i64();
    let to_data = |name: &str| restore(None, into(&format!("/data/{name}")), "keep");
    let answer = setup.order(&setup.anna, snapshot, to_data("one")).await;
    assert_eq!(answer.status, 200, "{}", answer.text);
    let pool = setup.server.app.store.pool();
    sqlx::query(
        "UPDATE jobs SET settings = json_set(settings, '$.image', json('{}')) WHERE id = ?",
    )
    .bind(job.unwrap())
    .execute(&pool)
    .await
    .unwrap();
    let answer = setup.order(&setup.anna, snapshot, to_data("two")).await;
    assert_eq!((answer.status, answer.code()), (422, "target"));
    setup.server.stop().await;
}

/// Whatever let it in: what the device is handed is looked at again.
#[tokio::test]
async fn an_order_of_a_member_for_another_device_is_not_handed_out() {
    let setup = Setup::new("other-device").await;
    setup.give(&[setup.own.id, setup.other.id]).await;
    let request = restore(Some(setup.other.id), into("/srv/new"), "keep");
    let order = setup
        .order(&setup.admin, setup.own_backups[0], request)
        .await;
    let order = order.body["id"].clone();
    sqlx::query("UPDATE commands SET ordered_by = ? WHERE id = ?")
        .bind(setup.anna_id)
        .bind(order.as_i64())
        .execute(&setup.server.app.store.pool())
        .await
        .unwrap();
    assert_eq!(setup.poll(&setup.other).await.len(), 0);
    assert_eq!(setup.state(&order).await, "cancelled");
    setup.server.stop().await;
}

/// Ordering and withdrawing in a loop fills neither the database nor the list of what happened.
#[tokio::test]
async fn a_member_orders_only_so_often_and_closed_orders_leave_nothing() {
    let setup = Setup::new("orders-per-hour").await;
    let pool = setup.server.app.store.pool();
    let snapshot = setup.own_backups[0];
    let paths: Vec<String> = (0..1000)
        .map(|number| format!("/home/me/{number:0100}.txt"))
        .collect();
    let order = async |cookie: &str, number: u32| {
        let target = into(&format!("/home/me/{number}"));
        let mut request = restore(None, target, "keep");
        request["paths"] = json!(paths);
        setup.order(cookie, snapshot, request).await
    };
    let withdraw = async |order: &Answer| {
        let path = format!("/commands/{}/cancel", order.body["id"]);
        let answer = setup.server.post(&path, &setup.anna, Value::Null).await;
        assert_eq!(answer.status, 204);
    };
    for number in 0..30 {
        let answer = order(&setup.anna, number).await;
        assert_eq!(answer.status, 200, "{number}: {}", answer.text);
        // The same order is still that one.
        let again = order(&setup.anna, number).await;
        assert_eq!(again.body["id"], answer.body["id"]);
        withdraw(&answer).await;
    }
    let refused = order(&setup.anna, 30).await;
    assert_eq!((refused.status, refused.code()), (429, "too_many_restores"));
    let seconds = refused.head.lines().find_map(|line| {
        let (name, value) = line.split_once(": ")?;
        name.eq_ignore_ascii_case("retry-after").then_some(value)
    });
    let seconds: u32 = seconds.unwrap().trim().parse().unwrap();
    assert!((3500..=3601).contains(&seconds), "{seconds}");
    assert_eq!(order(&setup.admin, 30).await.status, 200, "only hers");

    let left: i64 = sqlx::query_scalar(
        "SELECT SUM(length(action) + length(result)) FROM commands WHERE ordered_by = ?",
    )
    .bind(setup.anna_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(left < 30 * 200, "{left} bytes");
    // The page about one still says what became of it.
    let listed = setup.get("/restores").await.body;
    assert_eq!(listed.as_array().unwrap().len(), 20);
    assert_eq!(listed[0]["state"], "cancelled");
    assert_eq!(listed[0]["device_name"], "Annas");

    let noted: Vec<Option<i64>> =
        sqlx::query_scalar("SELECT count FROM activity WHERE deed = 'restored' AND member_id = ?")
            .bind(setup.anna_id)
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(noted, [Some(30)], "one entry an hour, with how many");

    // The first of them was more than an hour ago.
    sqlx::query(
        "UPDATE commands SET created_ms = created_ms - 3600000
         WHERE id = (SELECT MIN(id) FROM commands WHERE ordered_by = ?)",
    )
    .bind(setup.anna_id)
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(order(&setup.anna, 31).await.status, 200);
    assert_eq!(order(&setup.anna, 32).await.status, 429);
    setup.server.stop().await;
}

#[tokio::test]
async fn an_agent_that_follows_links_gets_no_order_of_a_member() {
    let setup = Setup::new("links").await;
    let pool = setup.server.app.store.pool();
    let forget = || {
        sqlx::query("UPDATE devices SET features = 'keep_both' WHERE id = ?")
            .bind(setup.own.id)
            .execute(&pool)
    };
    let order = |cookie: &str| {
        let request = restore(None, original(), "keep");
        let cookie = cookie.to_owned();
        let setup = &setup;
        async move { setup.order(&cookie, setup.own_backups[0], request).await }
    };
    forget().await.unwrap();
    let answer = order(&setup.anna).await;
    assert_eq!((answer.status, answer.code()), (409, "unsupported"));
    let admins = order(&setup.admin).await;
    assert_eq!(admins.status, 200, "the admin's goes on as before");
    setup.poll(&setup.own).await;
    let annas = order(&setup.anna).await;
    assert_eq!(annas.status, 200);
    // An older agent came back in the meantime.
    let path = "/poll?revision=99&agent_version=1&features=keep_both";
    let polled = setup
        .server
        .agent("GET", path, &setup.own.token, Value::Null);
    let commands = polled.await.body["commands"].clone();
    let ids: Vec<&Value> = commands
        .as_array()
        .unwrap()
        .iter()
        .map(|it| &it["id"])
        .collect();
    assert_eq!(ids, [&admins.body["id"]]);
    assert_eq!(setup.state(&annas.body["id"]).await, "failed");
    setup.server.stop().await;
}

/// Between the order and the device days can pass.
#[tokio::test]
async fn the_rights_are_looked_at_again_when_the_device_takes_the_order() {
    let setup = Setup::new("rights-again").await;
    let server = &setup.server;
    let snapshot = setup.own_backups[0];
    let locked = async |locked: bool| {
        let path = format!("/members/{}/locked", setup.anna_id);
        let body = json!({ "locked": locked, "password": PASSWORD });
        server.web("PUT", &path, &setup.admin, body).await
    };
    let order = async |target: Value| {
        let request = restore(None, target, "keep");
        let anna = server.sign_in("Anna", MEMBER_PASSWORD).await.cookie();
        let answer = setup.order(&anna, snapshot, request).await;
        assert_eq!(answer.status, 200, "{}", answer.text);
        answer.body["id"].clone()
    };

    let lost = order(original()).await;
    setup.give(&[]).await;
    assert_eq!(setup.poll(&setup.own).await.len(), 0);
    assert_eq!(setup.state(&lost).await, "cancelled");
    setup.give(&[setup.own.id]).await;

    // The device need not have asked in the meantime.
    let lost = order(original()).await;
    assert_eq!(locked(true).await.status, 204);
    assert_eq!(setup.state(&lost).await, "cancelled");
    assert_eq!(locked(false).await.status, 204);
    assert_eq!(setup.poll(&setup.own).await.len(), 0);

    // The job no longer has the folder.
    let (into_folder, stays) = (order(into("/home/me/new")).await, order(original()).await);
    sqlx::query(
        "UPDATE jobs SET settings = json_set(settings, '$.paths[0]', '/else') WHERE id = ?",
    )
    .bind(setup.own.job.job)
    .execute(&server.app.store.pool())
    .await
    .unwrap();
    let handed = setup.poll(&setup.own).await;
    assert_eq!(handed.len(), 1);
    assert_eq!(handed[0]["id"], stays);
    assert_eq!(setup.state(&into_folder).await, "cancelled");

    // Removing withdraws at once, but not what the device works on; the admin's stays the admin's.
    let request = restore(None, into("/x"), "keep");
    let admins = setup.order(&setup.admin, snapshot, request).await.body["id"].clone();
    let path = format!("/members/{}", setup.anna_id);
    server.web("DELETE", &path, &setup.admin, Value::Null).await;
    assert_eq!(setup.state(&stays).await, "cancelled");
    assert_eq!(setup.state(&admins).await, Value::Null);
    let handed = setup.poll(&setup.own).await;
    assert_eq!(handed.len(), 1);
    assert_eq!(handed[0]["id"], admins);
    setup.server.stop().await;
}

#[tokio::test]
async fn orders_of_two_people_stay_apart() {
    let setup = Setup::new("orders-apart").await;
    let snapshot = setup.own_backups[0];
    let request = || restore(None, original(), "keep");
    let admins = setup.order(&setup.admin, snapshot, request()).await.body["id"].clone();
    let annas = setup.order(&setup.anna, snapshot, request()).await.body["id"].clone();
    assert_ne!(admins, annas);
    let again = setup.order(&setup.anna, snapshot, request()).await.body["id"].clone();
    assert_eq!(annas, again);
    let cancel = async |order: &Value| {
        let path = format!("/commands/{order}/cancel");
        setup.server.post(&path, &setup.anna, Value::Null).await
    };
    assert_eq!(cancel(&admins).await.status, 404);
    assert_eq!(cancel(&annas).await.status, 204);
    let list = setup.server.get("/restores", &setup.admin).await.body;
    assert_eq!(list.as_array().unwrap().len(), 2, "the admin sees both");

    for number in 0..10 {
        let target = into(&format!("/home/me/{number}"));
        let answer = setup
            .order(&setup.anna, snapshot, restore(None, target, "keep"))
            .await;
        assert_eq!(answer.status, 200);
    }
    let answer = setup.order(&setup.anna, snapshot, request()).await;
    assert_eq!((answer.status, answer.code()), (409, "too_many_restores"));
    let target = into("/anywhere");
    let answer = setup
        .order(&setup.admin, snapshot, restore(None, target, "keep"))
        .await;
    assert_eq!(answer.status, 200, "she does not use up the admin's");
    setup.server.stop().await;
}

/// One entry for each kind of deed about a device, with its name and without that of a file.
#[tokio::test]
async fn downloads_restores_and_deleted_backups_are_noted() {
    let setup = Setup::new("deeds").await;
    let server = &setup.server;
    let [first, second] = setup.own_backups;
    let file = format!("/snapshots/{first}/file?path=/home/me/00000.txt");
    for path in [&file, &file, &format!("/snapshots/{first}/zip")] {
        assert_eq!(setup.get(path).await.status, 200);
    }
    setup
        .order(&setup.anna, second, restore(None, original(), "keep"))
        .await;
    let ids = json!({ "ids": [setup.other_backups[0], setup.other_backups[1], 9999] });
    let deleted = server.post("/snapshots/delete", &setup.admin, ids).await;
    assert_eq!(deleted.status, 200, "{}", deleted.text);
    let path = format!("/jobs/{}", setup.other.job.job);
    assert_eq!(
        server
            .web("DELETE", &path, &setup.admin, Value::Null)
            .await
            .status,
        204
    );
    let path = format!("/devices/{}", setup.other.id);
    assert_eq!(
        server
            .web("DELETE", &path, &setup.admin, Value::Null)
            .await
            .status,
        204
    );

    let found = server.get("/activity?limit=5", &setup.admin).await;
    let told: Vec<Value> = found
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|it| json!([it["deed"], it["member"], it["about"], it["count"]]))
        .collect();
    assert_eq!(
        json!(told),
        json!([
            ["device_deleted", null, "Foreign", null],
            ["job_deleted", null, "Job of Foreign", null],
            ["backups_deleted", null, "Foreign", 2],
            ["restored", "Anna", "Annas", null],
            ["downloaded", "Anna", "Annas", null],
        ])
    );
    assert!(!found.text.contains("0000"), "no names of files");
    setup.server.stop().await;
}

/// More than what is read ahead and lies in the buffers of the connection.
const LARGE_CHUNKS: usize = 24;
const LARGE_CHUNK: usize = 4 * 1024 * 1024;

#[tokio::test]
async fn a_download_ends_with_the_right_to_it() {
    let setup = Setup::new("download-ends").await;
    let server = &setup.server;
    let store = &server.app.store;
    let run = start(store, setup.own.job).await;
    let chunks: Vec<Vec<u8>> = (0..LARGE_CHUNKS)
        .map(|number| {
            let number = u8::try_from(number).unwrap();
            // Nothing to compress away.
            let mut state = u32::from(number) + 1;
            let noise = std::iter::repeat_with(|| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                state.to_be_bytes()[0]
            });
            noise.take(LARGE_CHUNK).collect()
        })
        .collect();
    for chunk in &chunks {
        put(store, run, chunk).await.unwrap();
    }
    let slices: Vec<&[u8]> = chunks.iter().map(Vec::as_slice).collect();
    let mut entries = vec![folder("/home/me")];
    entries.push(file("/home/me/large", &slices));
    store.put_page(run, 0, entries).await.unwrap();
    let done = end(RunState::Succeeded, 1);
    store.finish_run(run, done).await.unwrap();

    let whole = LARGE_CHUNKS * LARGE_CHUNK;
    let paths = [
        format!("/snapshots/{}/file?path=/home/me/large", run.run),
        format!("/snapshots/{}/zip", run.run),
    ];
    for path in &paths {
        // A reader who keeps the right gets it all.
        let read = read_with_pause(server, path, &setup.anna, async || {}).await;
        assert!(read >= whole, "{path}: {read}");
        for way in ["device", "session"] {
            let cookie = server.sign_in("Anna", MEMBER_PASSWORD).await.cookie();
            let end = async || match way {
                "device" => setup.give(&[]).await,
                _ => drop(server.post("/logout", &cookie, Value::Null).await),
            };
            let read = read_with_pause(server, path, &cookie, end).await;
            assert!(read < whole, "{path} {way}: {read} of {whole}");
            setup.give(&[setup.own.id]).await;
        }
    }
    setup.server.stop().await;
}

/// How many bytes come when something happens after the first of them.
async fn read_with_pause(
    server: &Server,
    path: &str,
    cookie: &str,
    between: impl AsyncFnOnce(),
) -> usize {
    let stream = TcpStream::connect(server.address).await.unwrap();
    let client = hangar_backup_tls::client_config(server.fingerprint).unwrap();
    let name = "localhost".try_into().unwrap();
    let mut stream = tokio_rustls::TlsConnector::from(std::sync::Arc::new(client))
        .connect(name, stream)
        .await
        .unwrap();
    let request = format!(
        "GET /api/v1{path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\nCookie: {cookie}\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    stream.flush().await.unwrap();
    let mut buffer = vec![0; 64 * 1024];
    let mut read = stream.read(&mut buffer).await.unwrap();
    assert!(buffer.starts_with(b"HTTP/1.1 200"));
    between().await;
    loop {
        match stream.read(&mut buffer).await {
            Ok(0) | Err(_) => return read,
            Ok(more) => read += more,
        }
    }
}

/// The types an agent reads stay what they are.
#[tokio::test]
async fn the_device_of_an_order_reads_and_answers_it() {
    let setup = Setup::new("order-goes-through").await;
    let server = &setup.server;
    let snapshot = setup.own_backups[0];
    let order = setup
        .order(&setup.anna, snapshot, restore(None, original(), "keep"))
        .await
        .body["id"]
        .clone();
    let handed = setup.poll(&setup.own).await.remove(0);
    let command: Command = serde_json::from_value(handed).unwrap();
    assert_eq!(json!(command.id), order);
    let path = format!("/commands/{order}/entries?page=0");
    let entries = server
        .agent("GET", &path, &setup.own.token, Value::Null)
        .await;
    assert_eq!(entries.status, 200);
    let result = json!({
        "result": "restored", "files": 1, "bytes": 3, "kept": 0, "failed": 0, "warnings": []
    });
    serde_json::from_value::<CommandResult>(result.clone()).unwrap();
    let path = format!("/commands/{order}/result");
    let answered = server.agent("POST", &path, &setup.own.token, result);
    assert_eq!(answered.await.status, 204);
    let listed = setup.get("/restores").await.body;
    assert_eq!(listed[0]["state"], "succeeded");
    setup.server.stop().await;
}
