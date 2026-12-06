//! Scanning finished downloads with oysterAV, after they complete (when the setting is on) or on request.

use std::path::PathBuf;
use std::sync::Arc;

use hauler_ipc::{RpcError, ScanReport, ScanState, TaskId, TaskInfo, TaskState};
use tracing::info;

use super::{Manager, now};

impl Manager {
    /// Scan a completed download's file now; answers the task, marked as being scanned. The answer
    /// arrives as a task update. A scan already under way is left to finish.
    pub fn scan(self: &Arc<Self>, id: TaskId) -> Result<TaskInfo, RpcError> {
        if super::is_tracked(id) {
            return Err(self.refuse_tracked(id));
        }
        let (info, path) = {
            let mut inner = self.inner.lock().unwrap();
            let entry = inner.tasks.get_mut(&id).ok_or_else(|| RpcError::not_found(id))?;
            if entry.info.state != TaskState::Completed {
                return Err(RpcError::new(RpcError::INVALID_STATE, "only a completed download can be scanned"));
            }
            let name = entry.info.name.clone().filter(|n| super::is_plain_name(n));
            let Some(name) = name else {
                return Err(RpcError::new(RpcError::INVALID_STATE, "this download has no file to scan"));
            };
            if entry.info.scan.as_ref().is_some_and(|r| r.state == ScanState::Scanning) {
                return Ok(entry.info.clone());
            }
            entry.info.scan = Some(ScanReport { state: ScanState::Scanning, detail: String::new(), at: now() });
            let info = entry.info.clone();
            let path = PathBuf::from(&entry.info.dir).join(name);
            self.changed(&inner, id);
            (info, path)
        };
        let m = self.clone();
        tokio::spawn(async move {
            let report = crate::scan::scan_file(&path).await;
            info!("scan of download {id}: {}", report.state.as_str());
            m.finish_scan(id, report);
        });
        Ok(info)
    }

    /// Keep what oysterAV said, unless the download is gone or a newer scan has started.
    /// A clean file is unpacked next, when that is on.
    pub(super) fn finish_scan(self: &Arc<Self>, id: TaskId, report: ScanReport) {
        let mut inner = self.inner.lock().unwrap();
        let extract = inner.settings.extract;
        let Some(entry) = inner.tasks.get_mut(&id) else { return };
        let unpack = report.state == ScanState::Clean && extract && !super::in_handoff_lane(&entry.info);
        entry.info.scan = Some(report);
        self.changed(&inner, id);
        drop(inner);
        if unpack {
            self.extract(id);
        }
    }
}
