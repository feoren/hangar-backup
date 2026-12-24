//! `connect` against a stand-in server, in plain HTTP and over pinned TLS.

mod support;

use std::sync::Arc;

use hangar_backup_agent::{connect, Access, ConnectError};
use hangar_backup_protocol::{Fingerprint, Invite};
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use support::{settings, Mock, TempDir, TOKEN};

fn invite(address: &str, code: &str, fingerprint: Option<Fingerprint>) -> String {
    Invite {
        address: address.to_owned(),
        code: code.to_owned(),
        fingerprint,
    }
    .to_string()
}

#[tokio::test]
async fn connecting_keeps_the_access_and_refuses_a_second_time() {
    let dir = TempDir::new("connect");
    let mock = Mock::start().await;
    mock.state().invite_code = Some("c0de".into());
    let settings = settings(dir.path());

    let text = invite(&mock.address, "c0de", None);
    let connected = connect(&settings, &text, Some("My laptop"), false)
        .await
        .unwrap();
    assert_eq!(connected.device_id, 7);
    let access = Access::load(dir.path()).unwrap();
    assert_eq!(access.token.0, TOKEN);
    assert_eq!(access.address, mock.address);
    assert_eq!(mock.state().enrolled[0].0, "My laptop");
    assert!(mock.state().violations.is_empty());

    // The existing access is kept, and the invite is not used up.
    mock.state().invite_code = Some("n3w".into());
    let again = connect(&settings, &invite(&mock.address, "n3w", None), None, false).await;
    assert!(matches!(again, Err(ConnectError::AlreadyConnected)));
    assert_eq!(mock.state().invite_code.as_deref(), Some("n3w"));
    connect(&settings, &invite(&mock.address, "n3w", None), None, true)
        .await
        .unwrap();
    assert_eq!(mock.state().enrolled.len(), 2);
}

#[tokio::test]
async fn a_wrong_invite_is_named_and_nothing_is_saved() {
    let dir = TempDir::new("connect-wrong");
    let mock = Mock::start().await;
    mock.state().invite_code = Some("right".into());
    let settings = settings(dir.path());
    let refused = connect(&settings, &invite(&mock.address, "zzz9", None), None, false).await;
    let error = refused.unwrap_err();
    assert!(matches!(error, ConnectError::Refused));
    assert!(!error.to_string().contains("zzz9"));
    assert!(!Access::exists(dir.path()));
    let garbage = connect(&settings, "not an invite", None, false).await;
    assert!(matches!(garbage, Err(ConnectError::Invite(_))));
    let name = connect(
        &settings,
        &invite(&mock.address, "right", None),
        Some("  "),
        false,
    )
    .await;
    assert!(matches!(name, Err(ConnectError::Name)));
    // Plain HTTP to another computer is refused before anything is sent.
    let plain = connect(&settings, "http://nas.local:8480/invite#abc", None, false).await;
    assert!(matches!(plain, Err(ConnectError::Invite(_))));
}

fn tls_server_config() -> (Arc<rustls::ServerConfig>, Fingerprint) {
    let made = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_owned()]).unwrap();
    let certificate: CertificateDer<'static> = made.cert.der().clone();
    let key = PrivateKeyDer::try_from(made.signing_key.serialize_der()).unwrap();
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![certificate.clone()], key)
        .unwrap();
    (
        Arc::new(config),
        hangar_backup_tls::fingerprint(&certificate),
    )
}

#[tokio::test]
async fn tls_accepts_exactly_the_pinned_certificate() {
    let (config, fingerprint) = tls_server_config();
    let mock = Mock::start_tls(config).await;
    let address = format!(
        "https://127.0.0.1:{}",
        mock.address.rsplit(':').next().unwrap()
    );
    mock.state().invite_code = Some("c0de".into());

    let wrong = tls_server_config().1;
    let dir = TempDir::new("connect-tls");
    let settings = settings(dir.path());
    let refused = connect(
        &settings,
        &invite(&address, "c0de", Some(wrong)),
        None,
        false,
    )
    .await;
    assert!(matches!(refused, Err(ConnectError::Api(_))));
    assert!(!Access::exists(dir.path()));
    assert!(mock.state().invite_code.is_some());

    let text = invite(&address, "c0de", Some(fingerprint));
    connect(&settings, &text, None, false).await.unwrap();
    let access = Access::load(dir.path()).unwrap();
    assert_eq!(access.fingerprint, Some(fingerprint));
    assert_eq!(access.address, address);
}

/// `run` refuses a folder that others can change. The invite works only once, so `connect` has to
/// refuse it before it uses the invite.
#[tokio::test]
async fn a_folder_others_can_change_is_refused_and_the_invite_stays() {
    let dir = TempDir::new("connect-open");
    let mock = Mock::start().await;
    mock.state().invite_code = Some("c0de".into());
    let open = dir.path().join("open");
    std::fs::create_dir(&open).unwrap();
    open_to_everybody(&open);
    let text = invite(&mock.address, "c0de", None);
    let mut in_the_open = settings(dir.path());
    in_the_open.dir = open.clone();
    let refused = connect(&in_the_open, &text, None, false).await.unwrap_err();
    let refused = refused.to_string();
    assert!(
        refused.starts_with("the folder for the agent is not safe: the folder"),
        "{refused}"
    );
    assert!(mock.state().enrolled.is_empty());
    assert!(!Access::exists(&open));

    // A folder that is not there is made as `run` accepts it.
    let mut fresh = settings(dir.path());
    fresh.dir = dir.path().join("fresh");
    connect(&fresh, &text, None, false).await.unwrap();
    Access::check_protected(&fresh.dir).unwrap();
}

fn open_to_everybody(folder: &std::path::Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o777)).unwrap();
    }
    #[cfg(windows)]
    {
        let granted = std::process::Command::new("icacls")
            .arg(folder)
            .args(["/grant", "*S-1-1-0:(OI)(CI)M"])
            .output()
            .unwrap();
        assert!(granted.status.success());
    }
}
