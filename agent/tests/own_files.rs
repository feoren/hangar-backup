//! A job over a whole drive walks past the agent's own folder: nothing of it, above all not the
//! token of the device, may end up in the backup.

mod support;

use hangar_backup_agent::Access;
use hangar_backup_protocol::agent::DeviceToken;
use hangar_backup_protocol::{EntryKind, RunState};
use support::{entries, job, restore, run_command, settings, until, Agent, Mock, TempDir, TOKEN};

#[tokio::test]
async fn the_token_of_the_device_is_not_backed_up() {
    let drive = TempDir::new("own-files");
    #[cfg(windows)]
    support::close_to_others(drive.path());
    let data = drive.path().join("ProgramData/agent");
    std::fs::create_dir_all(data.join("hooks")).unwrap();
    std::fs::write(data.join("hooks/dump.ps1"), "the operator's").unwrap();
    std::fs::write(data.join("thesis.docx"), "the operator's").unwrap();
    let mock = Mock::start().await;
    {
        let mut state = mock.state();
        state.revision = 1;
        state.jobs = vec![job(3, vec![drive.protocol("ProgramData")], &[])];
    }
    Access {
        address: mock.address.clone(),
        fingerprint: None,
        device_id: 7,
        token: DeviceToken(TOKEN.into()),
    }
    .save(&data)
    .unwrap();
    // Twice: the second run meets every file the agent wrote during the first.
    for command in [11, 12] {
        {
            let mut state = mock.state();
            state.commands = vec![run_command(command, 3)];
            state.finish = None;
            state.pages.clear();
        }
        let agent = Agent::start(settings(&data));
        until(&mock, "finish", |state| state.finish.is_some()).await;
        agent.stop().await.unwrap();
    }

    let state = mock.state();
    let finish = state.finish.as_ref().unwrap();
    assert_eq!(finish.state, RunState::Succeeded, "{finish:?}");
    let mut files = Vec::new();
    for entry in entries(&state) {
        if let EntryKind::File { .. } = &entry.kind {
            assert!(!String::from_utf8_lossy(&restore(&state, &entry)).contains(TOKEN));
            files.push(entry.path.rsplit('/').next().unwrap().to_owned());
        }
    }
    files.sort();
    files.dedup();
    assert_eq!(files, ["dump.ps1", "thesis.docx"]);
}
