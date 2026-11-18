use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{params, Connection, OpenFlags, OptionalExtension, TransactionBehavior};

use super::model::{
    AuthorizationRequirement, ConfirmationStatus, OperationError, OperationErrorCode,
    OperationHistoryEntry, OperationPreview, OperationState, PreviewStatus,
};

const HISTORY_LIMIT: usize = 200;

pub(crate) struct OperationStore {
    connection: Connection,
}

impl OperationStore {
    pub(crate) fn open_default() -> Result<Self, OperationError> {
        let data_home = std::env::var_os("XDG_DATA_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME")
                    .filter(|value| !value.is_empty())
                    .map(|home| PathBuf::from(home).join(".local/share"))
            })
            .ok_or_else(|| persistence_error("Neither XDG_DATA_HOME nor HOME is available."))?;
        let directory = data_home.join("steward");
        std::fs::create_dir_all(&directory).map_err(|error| {
            persistence_error(format!("Could not create history directory: {error}"))
        })?;
        Self::open(directory.join("operations.sqlite3"))
    }

    pub(crate) fn open(path: impl AsRef<Path>) -> Result<Self, OperationError> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| {
                persistence_error(format!("Could not create history directory: {error}"))
            })?;
        }
        create_private_file_if_missing(path)?;
        let connection = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_FULL_MUTEX,
        )
        .map_err(sqlite_error)?;
        connection
            .busy_timeout(Duration::from_secs(3))
            .map_err(sqlite_error)?;
        connection
            .execute_batch("PRAGMA foreign_keys = ON;")
            .map_err(sqlite_error)?;
        migrate(&connection)?;
        set_private_file_permissions(path)?;
        Ok(Self { connection })
    }

    pub(crate) fn persist_preview(
        &mut self,
        preview: &OperationPreview,
    ) -> Result<OperationPreview, OperationError> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sqlite_error)?;
        let active_operation_exists: i64 = transaction
            .query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM operations
                    WHERE target_installation_id = ?1
                      AND state IN ('preparing', 'awaiting_confirmation',
                                    'awaiting_authorization', 'approved', 'running')
                 )",
                [&preview.target.installation.value],
                |row| row.get(0),
            )
            .map_err(sqlite_error)?;
        if active_operation_exists != 0 {
            return Err(OperationError {
                code: OperationErrorCode::DuplicateOperation,
                message: "An active operation already exists for this installation.".to_owned(),
            });
        }

        let preview_json = serde_json::to_string(preview).map_err(json_error)?;
        transaction
            .execute(
                "INSERT INTO operations (
                    operation_id, operation_type, target_installation_id,
                    target_display_name, source, scope, state, preview_status,
                    started_at_epoch_ms, completed_at_epoch_ms, outcome,
                    error_code, error_message, preview_json
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                params![
                    preview.operation_id.value,
                    enum_value(&preview.operation_type)?,
                    preview.target.installation.value,
                    preview.target.display_name,
                    preview.target.source.as_ref().map(enum_value).transpose()?,
                    preview.target.scope.as_ref().map(enum_value).transpose()?,
                    enum_value(&preview.state)?,
                    enum_value(&preview.preview_status)?,
                    to_sqlite_timestamp(preview.started_at_epoch_ms),
                    to_sqlite_timestamp(preview.completed_at_epoch_ms),
                    preview
                        .result
                        .as_ref()
                        .map(|result| enum_value(&result.outcome))
                        .transpose()?,
                    preview
                        .error
                        .as_ref()
                        .map(|error| enum_value(&error.code))
                        .transpose()?,
                    preview.error.as_ref().map(|error| error.message.as_str()),
                    preview_json,
                ],
            )
            .map_err(sqlite_error)?;
        transaction.commit().map_err(sqlite_error)?;
        Ok(preview.clone())
    }

    pub(crate) fn cancel(
        &mut self,
        operation_id: &str,
    ) -> Result<OperationPreview, OperationError> {
        let mut preview = self.load_preview(operation_id)?;
        match preview.state {
            OperationState::Preparing
            | OperationState::AwaitingConfirmation
            | OperationState::AwaitingAuthorization
            | OperationState::Approved => {}
            OperationState::Running => {
                return Err(OperationError {
                    code: OperationErrorCode::CancellationUnsupported,
                    message: "There is no running package transaction to cancel in this milestone."
                        .to_owned(),
                });
            }
            _ => {
                return Err(invalid_transition(
                    "Only pending operations can be cancelled.",
                ))
            }
        }
        preview.state = OperationState::Cancelled;
        preview.confirmation_status = ConfirmationStatus::Cancelled;
        preview.completed_at_epoch_ms = super::timestamp_epoch_ms();
        preview.result = Some(super::cancelled_result());
        self.update_preview(&preview)?;
        Ok(preview)
    }

    pub(crate) fn confirm(
        &mut self,
        operation_id: &str,
    ) -> Result<OperationPreview, OperationError> {
        let mut preview = self.load_preview(operation_id)?;
        if preview.state != OperationState::AwaitingConfirmation
            || preview.preview_status == PreviewStatus::Unsupported
        {
            return Err(invalid_transition(
                "Only a supported preview awaiting confirmation can be confirmed.",
            ));
        }
        preview.confirmation_status = ConfirmationStatus::Confirmed;
        preview.state = match preview.authorization_requirement {
            AuthorizationRequirement::NotRequired => OperationState::Approved,
            AuthorizationRequirement::PolkitRequired | AuthorizationRequirement::Unknown => {
                OperationState::AwaitingAuthorization
            }
            AuthorizationRequirement::PolkitUnavailable => {
                return Err(OperationError {
                    code: OperationErrorCode::AuthorizationUnavailable,
                    message: "The required Polkit authorization service is unavailable.".to_owned(),
                });
            }
        };
        self.update_preview(&preview)?;
        Ok(preview)
    }

    pub(crate) fn history(
        &self,
        limit: usize,
    ) -> Result<Vec<OperationHistoryEntry>, OperationError> {
        let limit = limit.clamp(1, HISTORY_LIMIT) as i64;
        let mut statement = self
            .connection
            .prepare(
                "SELECT preview_json FROM operations
                 ORDER BY started_at_epoch_ms DESC LIMIT ?1",
            )
            .map_err(sqlite_error)?;
        let previews = statement
            .query_map([limit], |row| row.get::<_, String>(0))
            .map_err(sqlite_error)?
            .map(|row| row.map_err(sqlite_error))
            .collect::<Result<Vec<_>, _>>()?;
        previews
            .iter()
            .map(|serialized| {
                let preview: OperationPreview =
                    serde_json::from_str(serialized).map_err(json_error)?;
                Ok(OperationHistoryEntry {
                    operation_id: preview.operation_id,
                    operation_type: preview.operation_type,
                    target_installation: preview.target.installation,
                    target_display_name: preview.target.display_name,
                    source: preview.target.source,
                    scope: preview.target.scope,
                    state: preview.state,
                    started_at_epoch_ms: preview.started_at_epoch_ms,
                    completed_at_epoch_ms: preview.completed_at_epoch_ms,
                    outcome: preview.result.map(|result| result.outcome),
                    error: preview.error,
                })
            })
            .collect()
    }

    fn load_preview(&self, operation_id: &str) -> Result<OperationPreview, OperationError> {
        let serialized: Option<String> = self
            .connection
            .query_row(
                "SELECT preview_json FROM operations WHERE operation_id = ?1",
                [operation_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(sqlite_error)?;
        serialized
            .ok_or_else(|| OperationError {
                code: OperationErrorCode::InvalidTarget,
                message: "Operation ID was not found in local history.".to_owned(),
            })
            .and_then(|serialized| serde_json::from_str(&serialized).map_err(json_error))
    }

    fn update_preview(&mut self, preview: &OperationPreview) -> Result<(), OperationError> {
        let preview_json = serde_json::to_string(preview).map_err(json_error)?;
        let changed = self
            .connection
            .execute(
                "UPDATE operations SET state = ?2, preview_status = ?3,
                    completed_at_epoch_ms = ?4, outcome = ?5,
                    error_code = ?6, error_message = ?7, preview_json = ?8
                 WHERE operation_id = ?1",
                params![
                    preview.operation_id.value,
                    enum_value(&preview.state)?,
                    enum_value(&preview.preview_status)?,
                    to_sqlite_timestamp(preview.completed_at_epoch_ms),
                    preview
                        .result
                        .as_ref()
                        .map(|result| enum_value(&result.outcome))
                        .transpose()?,
                    preview
                        .error
                        .as_ref()
                        .map(|error| enum_value(&error.code))
                        .transpose()?,
                    preview.error.as_ref().map(|error| error.message.as_str()),
                    preview_json,
                ],
            )
            .map_err(sqlite_error)?;
        if changed != 1 {
            return Err(OperationError {
                code: OperationErrorCode::InvalidTarget,
                message: "Operation ID was not found in local history.".to_owned(),
            });
        }
        Ok(())
    }
}

fn migrate(connection: &Connection) -> Result<(), OperationError> {
    let version: i64 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(sqlite_error)?;
    match version {
        0 => {
            let migration = include_str!("../../migrations/0001_operations.sql");
            let batch = format!("BEGIN IMMEDIATE;\n{migration}\nPRAGMA user_version = 1;\nCOMMIT;");
            connection.execute_batch(&batch).map_err(sqlite_error)
        }
        1 => Ok(()),
        _ => Err(persistence_error(format!(
            "Database schema version {version} is newer than this application."
        ))),
    }
}

fn enum_value<T: serde::Serialize>(value: &T) -> Result<String, OperationError> {
    serde_json::to_string(value)
        .map(|value| value.trim_matches('"').to_owned())
        .map_err(json_error)
}

fn to_sqlite_timestamp(value: Option<u64>) -> Option<i64> {
    value.and_then(|timestamp| i64::try_from(timestamp).ok())
}

fn persistence_error(message: impl Into<String>) -> OperationError {
    OperationError {
        code: OperationErrorCode::PersistenceFailed,
        message: message.into(),
    }
}

fn sqlite_error(error: rusqlite::Error) -> OperationError {
    persistence_error(format!("SQLite operation history error: {error}"))
}

fn json_error(error: serde_json::Error) -> OperationError {
    persistence_error(format!("Could not encode operation history: {error}"))
}

fn invalid_transition(message: &str) -> OperationError {
    OperationError {
        code: OperationErrorCode::InvalidStateTransition,
        message: message.to_owned(),
    }
}

#[cfg(unix)]
fn create_private_file_if_missing(path: &Path) -> Result<(), OperationError> {
    use std::fs::OpenOptions;
    use std::os::unix::fs::OpenOptionsExt;

    match OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
    {
        Ok(file) => drop(file),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => {
            return Err(persistence_error(format!(
                "Could not create operation history database: {error}"
            )));
        }
    }
    Ok(())
}

#[cfg(not(unix))]
fn create_private_file_if_missing(_path: &Path) -> Result<(), OperationError> {
    Ok(())
}

#[cfg(unix)]
fn set_private_file_permissions(path: &Path) -> Result<(), OperationError> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).map_err(|error| {
        persistence_error(format!(
            "Could not secure operation history database permissions: {error}"
        ))
    })
}

#[cfg(not(unix))]
fn set_private_file_permissions(_path: &Path) -> Result<(), OperationError> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::model::{InstallationScope, InstallationSource};
    use crate::operations::model::{
        InstallationIdentity, OperationOutcome, OperationTarget, OperationType, PreviewStatus,
    };

    fn temporary_database_path() -> PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or_default();
        std::env::temp_dir()
            .join(format!(
                "steward-operations-{}-{unique:x}",
                std::process::id()
            ))
            .join("history.sqlite3")
    }

    fn preview(operation_id: &str, state: OperationState) -> OperationPreview {
        OperationPreview {
            operation_id: super::super::model::OperationId {
                value: operation_id.to_owned(),
            },
            operation_type: OperationType::Uninstall,
            target: OperationTarget {
                installation: InstallationIdentity {
                    value: "rpm:example:/usr/share/applications/example.desktop".to_owned(),
                },
                display_name: Some("Example".to_owned()),
                source: Some(InstallationSource::Rpm),
                scope: Some(InstallationScope::System),
            },
            state,
            preview_status: PreviewStatus::Incomplete,
            affected_packages: Vec::new(),
            dependencies_added: Vec::new(),
            dependencies_removed: Vec::new(),
            dependency_effects_complete: false,
            disk_space_impact: None,
            warnings: Vec::new(),
            authorization_requirement: AuthorizationRequirement::PolkitRequired,
            confirmation_status: ConfirmationStatus::Pending,
            progress: None,
            result: None,
            error: None,
            preview_text: Some("not persisted".to_owned()),
            started_at_epoch_ms: Some(123),
            completed_at_epoch_ms: None,
        }
    }

    fn clean_database(path: &Path) {
        if let Some(directory) = path.parent() {
            let _ = std::fs::remove_dir_all(directory);
        }
    }

    #[test]
    fn persists_preview_without_command_output_and_rejects_duplicates() {
        let path = temporary_database_path();
        let mut store = OperationStore::open(&path).expect("SQLite database");
        let first = store
            .persist_preview(&preview(
                "operation-1",
                OperationState::AwaitingConfirmation,
            ))
            .expect("first preview");
        let duplicate = store
            .persist_preview(&preview(
                "operation-2",
                OperationState::AwaitingConfirmation,
            ))
            .expect_err("duplicate operation");

        assert_eq!(first.operation_id.value, "operation-1");
        assert_eq!(duplicate.code, OperationErrorCode::DuplicateOperation);
        assert_eq!(
            store
                .load_preview("operation-1")
                .expect("stored preview")
                .preview_text,
            None
        );
        assert_eq!(store.history(10).expect("history").len(), 1);
        drop(store);
        clean_database(&path);
    }

    #[test]
    fn confirmation_and_cancellation_follow_pending_states() {
        let path = temporary_database_path();
        let mut store = OperationStore::open(&path).expect("SQLite database");
        store
            .persist_preview(&preview(
                "operation-confirm",
                OperationState::AwaitingConfirmation,
            ))
            .expect("preview");
        let confirmed = store.confirm("operation-confirm").expect("confirmation");
        assert_eq!(confirmed.state, OperationState::AwaitingAuthorization);
        assert_eq!(confirmed.confirmation_status, ConfirmationStatus::Confirmed);

        let cancelled = store.cancel("operation-confirm").expect("cancellation");
        assert_eq!(cancelled.state, OperationState::Cancelled);
        assert_eq!(cancelled.confirmation_status, ConfirmationStatus::Cancelled);
        assert_eq!(
            cancelled.result.as_ref().unwrap().outcome,
            OperationOutcome::Cancelled
        );
        drop(store);
        clean_database(&path);
    }

    #[test]
    fn confirmation_does_not_advance_when_polkit_is_unavailable() {
        let path = temporary_database_path();
        let mut store = OperationStore::open(&path).expect("SQLite database");
        let mut preview = preview("operation-no-polkit", OperationState::AwaitingConfirmation);
        preview.authorization_requirement = AuthorizationRequirement::PolkitUnavailable;
        store.persist_preview(&preview).expect("preview");

        let error = store
            .confirm("operation-no-polkit")
            .expect_err("unavailable authorization must block confirmation");
        assert_eq!(error.code, OperationErrorCode::AuthorizationUnavailable);
        assert_eq!(
            store
                .load_preview("operation-no-polkit")
                .expect("pending preview")
                .state,
            OperationState::AwaitingConfirmation
        );

        drop(store);
        clean_database(&path);
    }
}
