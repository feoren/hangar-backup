//! The agent starts only with an access file that nobody besides the system, the administrators and
//! its own user can change: whoever could would name the server that gets the data and gives the
//! orders.

mod support;

use std::path::Path;

use hangar_backup_agent::{Access, AccessError, ServiceError};
use hangar_backup_protocol::agent::DeviceToken;
use support::{settings, Agent, Mock, TempDir, TOKEN};

fn access(address: &str) -> Access {
    Access {
        address: address.to_owned(),
        fingerprint: None,
        device_id: 7,
        token: DeviceToken(TOKEN.into()),
    }
}

/// Lets everybody write to the file, as a careless installation or a restored backup may.
fn loosen(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o666)).unwrap();
    }
    #[cfg(windows)]
    {
        // Everybody, by its name that does not depend on the language of the system.
        let granted = std::process::Command::new("icacls")
            .arg(path)
            .args(["/grant", "*S-1-1-0:(M)"])
            .output()
            .unwrap();
        assert!(granted.status.success());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_access_file_others_can_change_stops_the_agent() {
    let temp = TempDir::new("protection-refused");
    let dir = temp.path().join("agent");
    let mock = Mock::start().await;
    access(&mock.address).save(&dir).unwrap();
    loosen(&dir.join("access.json"));

    let mut agent = Agent::start(settings(&dir));
    let ended = agent.ended().await;
    assert!(
        matches!(
            ended,
            Err(ServiceError::Access(AccessError::Unprotected(_)))
        ),
        "{ended:?}"
    );
    // It never asked the server named in that file.
    assert_eq!(mock.state().polls, 0);

    // A new connection writes a new file, which is safe again.
    access(&mock.address).save(&dir).unwrap();
    Access::check_protected(&dir).unwrap();
    let agent = Agent::start(settings(&dir));
    agent.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_made_by_the_agent_is_one_only_its_user_and_the_administrators_decide_about() {
    let temp = TempDir::new("protection-made");
    let dir = temp.path().join("agent");
    access("https://nas.local:8480").save(&dir).unwrap();
    Access::check_protected(&dir).unwrap();
    assert!(matches!(
        Access::check_protected(&temp.path().join("nowhere")),
        Err(AccessError::Missing)
    ));
}
