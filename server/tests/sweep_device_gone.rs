//! A device is removed while a sweep looks at the backups: those of the others stay whole.

use std::time::Duration;

mod common;
use common::backups::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn removing_a_device_beside_a_sweep_leaves_the_others_whole() {
    let mut broken = Vec::new();
    for delay in [0_u64, 2, 5, 10, 20, 40, 80] {
        let folders = Folders::new(&format!("gone-{delay}"));
        let app = app(&folders).await;
        let store = &app.store;
        let first = add_job(store, 1).await;
        let other = add_job(store, 2).await;
        back_up(store, first, &[b"of the first"]).await;
        let mut kept = Vec::new();
        for number in 0..60 {
            let text = format!("content {number}");
            kept.push(back_up(store, other, &[text.as_bytes()]).await);
        }
        let sweep = tokio::spawn({
            let app = app.clone();
            async move { app.store.sweep().await }
        });
        tokio::time::sleep(Duration::from_millis(delay)).await;
        app.devices.remove(first.device).await.unwrap();
        // It finds its way without the device, instead of giving up.
        sweep.await.unwrap().unwrap();
        let mut lost = 0;
        for id in &kept {
            let whole = async {
                let entries = store.page(*id, 0).await?.unwrap();
                for entry in entries {
                    if let hangar_backup_protocol::EntryKind::File { chunks, .. } = entry.kind {
                        for chunk in chunks {
                            store.chunk(chunk.id).await?;
                        }
                    }
                }
                Ok::<_, hangar_backup_server::store::StoreError>(())
            };
            lost += usize::from(whole.await.is_err());
        }
        if lost > 0 {
            broken.push(delay);
        }
    }
    assert!(broken.is_empty(), "lost at {broken:?}");
}
