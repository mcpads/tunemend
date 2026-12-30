//! A project folder and its successful job cannot commit in one transaction.
//! Keep the exact result under a reserved MIDI export number across the rename.
//! Only a matching retry can turn that preparation into a completed export.

use super::*;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;

pub(super) const PREPARED: &str = "prepared_midi_export";

#[derive(Serialize, Deserialize)]
pub(super) struct StagedExport {
    project: String,
    id: String,
    pub(super) staging: PathBuf,
    pub(super) destination: PathBuf,
}

impl StagedExport {
    pub(super) fn create(
        project: &str,
        id: String,
        destination: PathBuf,
    ) -> Result<Self, ToolResponse> {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let staging =
            destination.with_file_name(format!(".tunemend-{}-{nonce}.partial", std::process::id()));
        let create = || -> std::io::Result<()> {
            if let Some(parent) = staging.parent() {
                fs::create_dir_all(parent)?;
            }
            // Never remove a previous process's unfinished delivery.
            fs::create_dir(&staging)
        };
        create().map_err(|e| ToolResponse::error(format!("cannot stage the export: {e}")))?;
        Ok(Self {
            project: project.to_owned(),
            id,
            staging,
            destination,
        })
    }

    fn preparation(&self, job_id: &str) -> Value {
        json!({"status": "error", "job_id": job_id, "result": self,
            "summary": "Project export is unfinished. Retry the same job with the build that started it or a newer one."})
    }

    pub(super) fn publish(
        self,
        service: &mut Service,
        job_id: &str,
        request_hash: &str,
        response: ToolResponse,
    ) -> ToolResponse {
        let prepare = service.store_mut(false).and_then(|store| {
            store.write(|writer| {
                writer.insert_document(&self.project, PREPARED, &self.id, &response)?;
                writer.record_job(
                    job_id,
                    "export_project",
                    request_hash,
                    &self.preparation(job_id),
                )
            })
        });
        if let Err(e) = prepare {
            let _ = fs::remove_dir_all(self.staging);
            return failure(job_id, e);
        }
        self.finish(service, job_id, response, false)
            .unwrap_or_else(|e| failure(job_id, e))
    }

    fn finish(
        &self,
        service: &mut Service,
        job_id: &str,
        mut response: ToolResponse,
        retry: bool,
    ) -> Result<ToolResponse, StoreError> {
        let plan: MidiExport = serde_json::from_value(response.result["midi_export"].clone())?;
        if response.status != Status::Ok
            || response.job_id.as_deref() != Some(job_id)
            || plan.id != self.id
        {
            return Err(StoreError(
                "the saved result does not match this export".into(),
            ));
        }
        if !retry || self.staging.try_exists()? || self.staging.is_symlink() {
            if retry {
                self.verify(&self.staging, &response.artifacts)?;
            }
            if self.destination.is_symlink() {
                return Err(StoreError("the destination is a link".into()));
            }
            if self.destination.try_exists()? {
                // Only an empty directory can be removed.
                fs::remove_dir(&self.destination)?;
            }
            fs::rename(&self.staging, &self.destination)?;
        } else {
            // The process stopped after rename and before the final transaction.
            self.verify(&self.destination, &response.artifacts)?;
        }
        service.store_mut(false)?.write(|writer| {
            writer.insert_document(&self.project, "midi_export", &self.id, &plan)?;
            writer.delete_document(&self.project, PREPARED, &self.id)?;
            writer.finish_job(
                job_id,
                "export_project",
                &serde_json::to_value(self)?,
                &serde_json::to_value(&response)?,
            )
        })?;
        response.replayed = retry;
        Ok(response)
    }

    fn verify(&self, root: &Path, artifacts: &[Artifact]) -> Result<(), StoreError> {
        let mut files = BTreeMap::new();
        let mut folders = BTreeSet::from([PathBuf::from("renders")]);
        for artifact in artifacts {
            let relative = Path::new(&artifact.path)
                .strip_prefix(&self.destination)
                .map_err(|_| StoreError("the recorded file is outside the export".into()))?;
            folders.extend(
                relative
                    .ancestors()
                    .skip(1)
                    .filter(|p| !p.as_os_str().is_empty())
                    .map(Path::to_owned),
            );
            files.insert(relative.to_owned(), &artifact.sha256);
        }
        if !fs::symlink_metadata(root)?.is_dir() {
            return Err(StoreError(format!(
                "{} is not an export folder",
                root.display()
            )));
        }
        let mut remaining = vec![root.to_owned()];
        while let Some(dir) = remaining.pop() {
            for entry in fs::read_dir(dir)? {
                let entry = entry?;
                let path = entry.path();
                let relative = path.strip_prefix(root).expect("read within root");
                let kind = entry.file_type()?;
                if kind.is_dir() && folders.remove(relative) {
                    remaining.push(path);
                } else if kind.is_file()
                    && let Some(hash) = files.remove(relative)
                {
                    if crate::store::sha256_file(&path)? != *hash {
                        return Err(StoreError(format!("{} has changed", path.display())));
                    }
                } else {
                    return Err(StoreError(format!("unexpected entry {}", path.display())));
                }
            }
        }
        if let Some(missing) = files.keys().chain(folders.iter()).next() {
            return Err(StoreError(format!(
                "{} is missing",
                root.join(missing).display()
            )));
        }
        Ok(())
    }
}

pub(super) fn resume(
    service: &mut Service,
    job_id: &str,
    arguments: &Value,
    preparation: Value,
) -> ToolResponse {
    let recover = || -> Result<ToolResponse, StoreError> {
        let export: StagedExport = serde_json::from_value(preparation)?;
        let input: ExportProjectInput = serde_json::from_value(arguments.clone())?;
        if export.project != input.project
            || export.destination != std::path::absolute(service.workspace.join(input.destination))?
            || export.staging.parent() != export.destination.parent()
            || export.staging == export.destination
        {
            return Err(StoreError(
                "the original export location has changed".into(),
            ));
        }
        let response = service
            .store_mut(false)?
            .reader()
            .document(&export.project, PREPARED, &export.id)?
            .ok_or_else(|| StoreError("the prepared export is missing".into()))?;
        export.finish(service, job_id, response, true)
    };
    recover().unwrap_or_else(|e| failure(job_id, e))
}

fn failure(job_id: &str, error: StoreError) -> ToolResponse {
    ToolResponse {
        job_id: Some(job_id.to_owned()),
        ..ToolResponse::error(format!(
            "Project export unfinished. {error}. Retry the same job with the original files, or use a new job_id and folder for a new export."
        ))
    }
}
