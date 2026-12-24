//! The window that a click on the icon opens: how the backups stand, a chart of the last ones and
//! the history. The web view of the system draws it from pages built into this program. It loads
//! nothing else, runs no script but its own and gets its figures from the icon, never from a
//! network.

use std::borrow::Cow;
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use hangar_backup_agent::{Journal, Status};
use serde::Serialize;
use tao::dpi::LogicalSize;
use tao::event_loop::{EventLoopProxy, EventLoopWindowTarget};
use tao::window::{Icon, Window as Frame, WindowBuilder, WindowId};
use wry::http::{header, Request, Response, StatusCode};
use wry::{NewWindowResponse, WebContext, WebView, WebViewBuilder};

use crate::icon::{pause_wish, Signal};

const SCHEME: &str = "hangar";
/// Where the pages are, as the web view of each system names a scheme of its own.
#[cfg(windows)]
const HOME: &str = "http://hangar.localhost/";
#[cfg(not(windows))]
const HOME: &str = "hangar://localhost/";

/// Path, type and content of every page.
const PAGES: [(&str, &str, &[u8]); 4] = [
    (
        "/",
        "text/html; charset=utf-8",
        include_bytes!("window/index.html"),
    ),
    (
        "/window.css",
        "text/css; charset=utf-8",
        include_bytes!("window/window.css"),
    ),
    (
        "/window.js",
        "text/javascript; charset=utf-8",
        include_bytes!("window/window.js"),
    ),
    (
        "/logo.svg",
        "image/svg+xml",
        include_bytes!("../../web/public/logo.svg"),
    ),
];
const POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";
/// The words of the window in the 12 languages, by language.
const TEXTS: &str = include_str!("window/texts.json");

/// What the page gets to draw.
#[derive(Serialize)]
struct Shown<'a> {
    language: &'a str,
    texts: &'a serde_json::Value,
    status: Status,
    #[serde(rename = "statusText")]
    status_text: &'a str,
    /// Seconds since 1970.
    now: i64,
    journal: Option<&'a Journal>,
    /// The jobs the icon has asked a backup for that has not shown yet.
    asked: &'a [i64],
    /// The job of the last wish that came to nothing, and the key of what to say about it.
    note: Option<(i64, &'a str)>,
}

pub struct Window {
    /// Before the frame: fields drop in order, and the view must go before its window.
    view: WebView,
    frame: Frame,
    /// The page has its script and can be shown something.
    ready: bool,
}

impl Window {
    pub fn open(
        target: &EventLoopWindowTarget<Signal>,
        proxy: EventLoopProxy<Signal>,
        context: &mut WebContext,
        icon: Option<Icon>,
    ) -> anyhow::Result<Self> {
        let frame = WindowBuilder::new()
            .with_title("Hangar Backup")
            .with_inner_size(LogicalSize::new(380.0, 560.0))
            .with_min_inner_size(LogicalSize::new(320.0, 360.0))
            .with_window_icon(icon)
            .build(target)?;
        let builder = WebViewBuilder::new_with_web_context(context)
            .with_url(HOME)
            .with_custom_protocol(SCHEME.into(), |_, request| page(&request))
            .with_navigation_handler(|url| url.starts_with(HOME))
            .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
            .with_download_started_handler(|_, _| false)
            .with_devtools(false)
            .with_ipc_handler(move |request| {
                let signal = match request.body().as_str() {
                    "ready" => Signal::Ready,
                    "close" => Signal::Close,
                    other => match other.strip_prefix("start:").map(str::parse) {
                        Some(Ok(job)) => Signal::Start(job),
                        Some(Err(_)) => return,
                        None => match pause_wish(other) {
                            Some(pause) => Signal::Pause(pause),
                            None => return,
                        },
                    },
                };
                // Fails only when the loop has ended.
                let _ = proxy.send_event(signal);
            });
        #[cfg(windows)]
        let builder = {
            use wry::{ScrollBarStyle, WebViewBuilderExtWindows as _};
            builder
                .with_default_context_menus(false)
                .with_browser_accelerator_keys(false)
                .with_scroll_bar_style(ScrollBarStyle::FluentOverlay)
        };
        let view = builder.build(&frame)?;
        Ok(Self {
            frame,
            view,
            ready: false,
        })
    }

    /// Whether a window can be built at all. Windows without WebView2 cannot, and the menu then
    /// does not offer it; the other systems bring their web view along.
    pub fn available() -> bool {
        #[cfg(windows)]
        {
            wry::webview_version().is_ok()
        }
        #[cfg(not(windows))]
        {
            true
        }
    }

    pub fn id(&self) -> WindowId {
        self.frame.id()
    }

    pub fn ready(&mut self) {
        self.ready = true;
    }

    pub fn focus(&self) {
        self.frame.set_minimized(false);
        self.frame.set_focus();
    }

    /// Before the page is ready, it is shown nothing; it asks once it is.
    pub fn show(
        &self,
        language: &str,
        status: Status,
        status_text: &str,
        journal: Option<&Journal>,
        asked: &[i64],
        note: Option<(i64, &str)>,
    ) -> anyhow::Result<()> {
        if !self.ready {
            return Ok(());
        }
        let (language, texts) = texts(language);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let shown = Shown {
            language,
            texts,
            status,
            status_text,
            now: i64::try_from(now.as_secs()).unwrap_or(i64::MAX),
            journal,
            asked,
            note,
        };
        // JSON is a literal of the script: what the journal holds stays text.
        let script = format!("window.show({})", serde_json::to_string(&shown)?);
        self.view.evaluate_script(&script)?;
        Ok(())
    }
}

/// The words for a language tag such as `de-AT`, and the tag the page formats numbers and times
/// with; English when it is none of the 12.
fn texts(tag: &str) -> (&str, &'static serde_json::Value) {
    static ALL: OnceLock<serde_json::Value> = OnceLock::new();
    // Built into the program and checked by a test.
    let all = ALL.get_or_init(|| serde_json::from_str(TEXTS).unwrap_or_default());
    let base = tag.split(['-', '_']).next().unwrap_or_default();
    let found = all.as_object().and_then(|languages| {
        languages
            .iter()
            .find(|(language, _)| base.eq_ignore_ascii_case(language))
    });
    match found {
        // `Intl` wants a hyphen.
        Some((_, texts)) if !tag.contains('_') => (tag, texts),
        Some((language, texts)) => (language.as_str(), texts),
        None => ("en", &all["en"]),
    }
}

fn page(request: &Request<Vec<u8>>) -> Response<Cow<'static, [u8]>> {
    let found = PAGES
        .iter()
        .find(|(path, _, _)| *path == request.uri().path());
    let answer = Response::builder()
        .header(header::CONTENT_SECURITY_POLICY, POLICY)
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::CACHE_CONTROL, "no-store");
    let built = match found {
        Some((_, kind, content)) => answer
            .header(header::CONTENT_TYPE, *kind)
            .body(Cow::Borrowed(*content)),
        None => answer
            .status(StatusCode::NOT_FOUND)
            .body(Cow::Borrowed(&b""[..])),
    };
    // Only fixed headers go in, so it is always built.
    built.unwrap_or_else(|_| Response::new(Cow::Borrowed(&b""[..])))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_language_has_every_word() {
        let all: serde_json::Value = serde_json::from_str(TEXTS).unwrap();
        let languages = all.as_object().unwrap();
        assert_eq!(languages.len(), 12);
        let english = languages["en"].as_object().unwrap();
        for (language, texts) in languages {
            let texts = texts.as_object().unwrap();
            let mut keys: Vec<_> = texts.keys().collect();
            let mut wanted: Vec<_> = english.keys().collect();
            keys.sort();
            wanted.sort();
            assert_eq!(keys, wanted, "{language}");
            assert!(texts
                .values()
                .all(|text| text.as_str().is_some_and(|text| !text.is_empty())));
        }
        assert_eq!(texts("de-AT").0, "de-AT");
        assert_eq!(texts("pt_BR").0, "pt");
        assert_eq!(texts("nl").0, "en");
        assert_eq!(texts("de").1["runs"], "Verlauf");
    }

    #[test]
    fn the_page_carries_the_same_policy_as_the_header() {
        let page = include_str!("window/index.html");
        assert!(page.contains(&format!("content=\"{POLICY}\"")));
    }

    #[test]
    fn only_the_own_pages_are_served() {
        let ask = |path: &str| {
            page(
                &Request::get(format!("{HOME}{}", &path[1..]))
                    .body(Vec::new())
                    .unwrap(),
            )
        };
        for (path, kind, _) in PAGES {
            let answer = ask(path);
            assert_eq!(answer.status(), StatusCode::OK, "{path}");
            assert_eq!(answer.headers()[header::CONTENT_TYPE], kind);
            assert_eq!(answer.headers()[header::CONTENT_SECURITY_POLICY], POLICY);
        }
        assert_eq!(ask("/../Cargo.toml").status(), StatusCode::NOT_FOUND);
        assert_eq!(ask("/other").status(), StatusCode::NOT_FOUND);
    }
}
