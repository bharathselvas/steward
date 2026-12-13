use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{params, Connection, OpenFlags, OptionalExtension, TransactionBehavior};

use super::model::{
    AuthorizationRequirement, ConfirmationStatus, OperationError, OperationErrorCode,
    OperationHistoryEntry, OperationPreview, OperationState, PreviewStatus, UpdateAllPreview,
    UpdateAllState,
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

    /// Cancels previews for `installation_id` that were shown but never
    /// confirmed. A preview the user walked away from must not block a new
    /// preview of the same application. Confirmed, authorized or running
    /// operations are left untouched.
    pub(crate) fn supersede_unconfirmed_previews(
        &mut self,
        installation_id: &str,
    ) -> Result<usize, OperationError> {
        let stale: Vec<String> = {
            let mut statement = self
                .connection
                .prepare(
                    "SELECT operation_id FROM operations
                     WHERE target_installation_id = ?1
                       AND state = 'awaiting_confirmation'",
                )
                .map_err(sqlite_error)?;
            let rows = statement
                .query_map([installation_id], |row| row.get::<_, String>(0))
                .map_err(sqlite_error)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(sqlite_error)?;
            rows
        };
        let mut superseded = 0;
        for operation_id in stale {
            match self.cancel(&operation_id) {
                Ok(_) => superseded += 1,
                // Another writer moved it on (confirmed or cancelled) first;
                // the duplicate check in persist_preview still applies.
                Err(error) if error.code == OperationErrorCode::InvalidStateTransition => {}
                Err(error) => return Err(error),
            }
        }
        Ok(superseded)
    }

    pub(crate) fn persist_preview(
        &mut self,
        preview: &OperationPreview,
    ) -> Result<OperationPreview, OperationError> {
        self.supersede_unconfirmed_previews(&preview.target.installation.value)?;
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sqlite_error)?;
        let active_operation_exists: i64 = transaction
            .query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM operations
                    WHERE target_installation_id = ?1
                      AND state IN ('preparing', 'validating_target', 'preview_ready',
                                    'awaiting_confirmation', 'awaiting_authorization',
                                    'approved', 'running', 'verifying_result',
                                    'partially_completed')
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
        if preview.target.source == Some(crate::inventory::InstallationSource::Rpm) {
            let source = enum_value(&crate::inventory::InstallationSource::Rpm)?;
            let mut statement = transaction
                .prepare(
                    "SELECT preview_json FROM operations
                     WHERE source = ?1
                       AND state IN ('preparing', 'validating_target', 'preview_ready',
                                     'awaiting_confirmation', 'awaiting_authorization',
                                     'approved', 'running', 'verifying_result',
                                     'partially_completed')",
                )
                .map_err(sqlite_error)?;
            let active_previews = statement
                .query_map([source], |row| row.get::<_, String>(0))
                .map_err(sqlite_error)?
                .map(|row| row.map_err(sqlite_error))
                .collect::<Result<Vec<_>, _>>()?;
            for serialized in active_previews {
                let active: OperationPreview =
                    serde_json::from_str(&serialized).map_err(json_error)?;
                if super::rpm::same_rpm_package_identity(
                    active.target.backend_identity.as_deref(),
                    preview.target.backend_identity.as_deref(),
                ) {
                    return Err(OperationError {
                        code: OperationErrorCode::DuplicateOperation,
                        message: "An active operation already targets this RPM package.".to_owned(),
                    });
                }
            }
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
        transaction
            .execute(
                "INSERT INTO operation_events (operation_id, state, recorded_at_epoch_ms, message)
                 VALUES (?1, ?2, ?3, ?4)",
                params![
                    preview.operation_id.value,
                    enum_value(&preview.state)?,
                    to_sqlite_timestamp(preview.started_at_epoch_ms),
                    preview
                        .progress
                        .as_ref()
                        .map(|progress| progress.message.as_str()),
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
                    message: "This running operation cannot be cancelled.".to_owned(),
                });
            }
            _ => {
                return Err(invalid_transition(
                    "Only pending operations can be cancelled.",
                ))
            }
        }
        let expected_state = preview.state.clone();
        preview.state = OperationState::Cancelled;
        preview.confirmation_status = ConfirmationStatus::Cancelled;
        preview.completed_at_epoch_ms = super::timestamp_epoch_ms();
        preview.result = Some(super::cancelled_result());
        self.update_preview(&preview, &expected_state)?;
        Ok(preview)
    }

    pub(crate) fn get(&self, operation_id: &str) -> Result<OperationPreview, OperationError> {
        self.load_preview(operation_id)
    }

    pub(crate) fn begin_execution(
        &mut self,
        operation_id: &str,
    ) -> Result<OperationPreview, OperationError> {
        let mut preview = self.load_preview(operation_id)?;
        if !matches!(
            preview.state,
            OperationState::Approved | OperationState::AwaitingAuthorization
        ) || preview.confirmation_status != ConfirmationStatus::Confirmed
            || preview.preview_status == PreviewStatus::Unsupported
        {
            return Err(invalid_transition(
                "Only a confirmed, supported operation preview can be executed.",
            ));
        }
        let expected_state = preview.state.clone();
        preview.state = OperationState::Running;
        preview.progress = Some(super::progress("Starting package transaction."));
        self.update_preview(&preview, &expected_state)?;
        Ok(preview)
    }

    pub(crate) fn fail_pending(
        &mut self,
        operation_id: &str,
        code: OperationErrorCode,
        message: &str,
    ) -> Result<OperationPreview, OperationError> {
        let mut preview = self.load_preview(operation_id)?;
        let expected_state = preview.state.clone();
        if !matches!(
            expected_state,
            OperationState::AwaitingConfirmation
                | OperationState::AwaitingAuthorization
                | OperationState::Approved
        ) {
            return Err(invalid_transition(
                "Only a pending operation can be invalidated before execution.",
            ));
        }
        let error = OperationError {
            code,
            message: message.to_owned(),
        };
        preview.state = OperationState::Failed;
        preview.error = Some(error.clone());
        preview.completed_at_epoch_ms = super::timestamp_epoch_ms();
        preview.result = Some(super::model::OperationResult {
            outcome: super::model::OperationOutcome::Failed,
            completed_at_epoch_ms: preview.completed_at_epoch_ms,
            message: Some(message.to_owned()),
            error: Some(error),
        });
        self.update_preview(&preview, &expected_state)?;
        Ok(preview)
    }

    pub(crate) fn update_progress(
        &mut self,
        operation_id: &str,
        progress: super::model::OperationProgress,
    ) -> Result<(), OperationError> {
        let mut preview = self.load_preview(operation_id)?;
        if preview.state != OperationState::Running {
            return Err(invalid_transition("Progress requires a running operation."));
        }
        preview.progress = Some(progress);
        self.update_preview(&preview, &OperationState::Running)
    }

    pub(crate) fn resume_for_reconciliation(
        &mut self,
        operation_id: &str,
    ) -> Result<OperationPreview, OperationError> {
        let mut preview = self.load_preview(operation_id)?;
        match preview.state {
            OperationState::Running => return Ok(preview),
            OperationState::PartiallyCompleted => {}
            _ => {
                return Err(invalid_transition(
                    "Only an unfinished operation can be reconciled.",
                ));
            }
        }
        let expected_state = preview.state.clone();
        preview.state = OperationState::Running;
        preview.completed_at_epoch_ms = None;
        preview.result = None;
        preview.error = None;
        preview.progress = Some(super::progress(
            "Reconciling the saved package-manager transaction.",
        ));
        self.update_preview(&preview, &expected_state)?;
        Ok(preview)
    }

    pub(crate) fn set_snap_change_id(
        &mut self,
        operation_id: &str,
        change_id: String,
    ) -> Result<(), OperationError> {
        let mut preview = self.load_preview(operation_id)?;
        if preview.state != OperationState::Running {
            return Err(invalid_transition(
                "A snapd change ID can only be recorded for a running operation.",
            ));
        }
        preview.snap_change_id = Some(change_id);
        preview.progress = Some(super::progress(
            "snapd accepted the request; monitoring its change.",
        ));
        self.update_preview(&preview, &OperationState::Running)
    }

    pub(crate) fn set_packagekit_transaction_id(
        &mut self,
        operation_id: &str,
        transaction_id: String,
    ) -> Result<(), OperationError> {
        let mut preview = self.load_preview(operation_id)?;
        if preview.state != OperationState::Running {
            return Err(invalid_transition(
                "A PackageKit transaction ID can only be recorded for a running operation.",
            ));
        }
        preview.packagekit_transaction_id = Some(transaction_id);
        preview.progress = Some(super::progress(
            "PackageKit accepted the request; monitoring its transaction.",
        ));
        self.update_preview(&preview, &OperationState::Running)
    }

    pub(crate) fn finish(
        &mut self,
        mut preview: OperationPreview,
    ) -> Result<OperationPreview, OperationError> {
        preview.progress = None;
        self.update_preview(&preview, &OperationState::VerifyingResult)?;
        Ok(preview)
    }

    pub(crate) fn begin_verification(
        &mut self,
        mut preview: OperationPreview,
    ) -> Result<OperationPreview, OperationError> {
        preview.state = OperationState::VerifyingResult;
        preview.progress = Some(super::progress("Verifying installed package state."));
        self.update_preview(&preview, &OperationState::Running)?;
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
        self.update_preview(&preview, &OperationState::AwaitingConfirmation)?;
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

    pub(crate) fn persist_update_all(
        &mut self,
        preview: &UpdateAllPreview,
    ) -> Result<UpdateAllPreview, OperationError> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sqlite_error)?;
        let active: i64 = transaction
            .query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM update_all_operations
                    WHERE state IN ('preparing', 'awaiting_confirmation', 'approved', 'running')
                 )",
                [],
                |row| row.get(0),
            )
            .map_err(sqlite_error)?;
        if active != 0 {
            return Err(OperationError {
                code: OperationErrorCode::DuplicateOperation,
                message: "An Update All operation is already active.".to_owned(),
            });
        }
        let serialized = serde_json::to_string(preview).map_err(json_error)?;
        transaction
            .execute(
                "INSERT INTO update_all_operations (
                    operation_id, state, started_at_epoch_ms,
                    completed_at_epoch_ms, preview_json
                 ) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    preview.operation_id.value,
                    enum_value(&preview.state)?,
                    to_sqlite_timestamp(preview.started_at_epoch_ms),
                    to_sqlite_timestamp(preview.completed_at_epoch_ms),
                    serialized,
                ],
            )
            .map_err(sqlite_error)?;
        transaction.commit().map_err(sqlite_error)?;
        Ok(preview.clone())
    }

    pub(crate) fn get_update_all(
        &self,
        operation_id: &str,
    ) -> Result<UpdateAllPreview, OperationError> {
        let serialized: Option<String> = self
            .connection
            .query_row(
                "SELECT preview_json FROM update_all_operations WHERE operation_id = ?1",
                [operation_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(sqlite_error)?;
        serialized
            .ok_or_else(|| OperationError {
                code: OperationErrorCode::InvalidTarget,
                message: "Update All operation ID was not found in local history.".to_owned(),
            })
            .and_then(|serialized| serde_json::from_str(&serialized).map_err(json_error))
    }

    /// Persists an Update All batch if it is still in `expected_state`.
    ///
    /// A cancellation request is sticky: once any writer has recorded
    /// `cancellation_requested`, a later write from a stale in-memory copy
    /// cannot clear it. The merged flag is written back into `preview` so the
    /// caller observes the request immediately.
    pub(crate) fn update_update_all(
        &mut self,
        preview: &mut UpdateAllPreview,
        expected_state: &UpdateAllState,
    ) -> Result<(), OperationError> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sqlite_error)?;
        let stored: Option<String> = transaction
            .query_row(
                "SELECT preview_json FROM update_all_operations WHERE operation_id = ?1",
                [&preview.operation_id.value],
                |row| row.get(0),
            )
            .optional()
            .map_err(sqlite_error)?;
        if let Some(stored) = stored {
            let stored: UpdateAllPreview = serde_json::from_str(&stored).map_err(json_error)?;
            if stored.cancellation_requested {
                preview.cancellation_requested = true;
            }
        }
        let serialized = serde_json::to_string(&*preview).map_err(json_error)?;
        let changed = transaction
            .execute(
                "UPDATE update_all_operations
                 SET state = ?2, completed_at_epoch_ms = ?3, preview_json = ?4
                 WHERE operation_id = ?1 AND state = ?5",
                params![
                    preview.operation_id.value,
                    enum_value(&preview.state)?,
                    to_sqlite_timestamp(preview.completed_at_epoch_ms),
                    serialized,
                    enum_value(expected_state)?,
                ],
            )
            .map_err(sqlite_error)?;
        if changed != 1 {
            return Err(invalid_transition(
                "Update All state changed unexpectedly; the transition was rejected.",
            ));
        }
        transaction.commit().map_err(sqlite_error)?;
        Ok(())
    }

    pub(crate) fn update_all_history(
        &self,
        limit: usize,
    ) -> Result<Vec<UpdateAllPreview>, OperationError> {
        let limit = limit.clamp(1, HISTORY_LIMIT) as i64;
        let mut statement = self
            .connection
            .prepare(
                "SELECT preview_json FROM update_all_operations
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
            .map(|serialized| serde_json::from_str(serialized).map_err(json_error))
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

    fn update_preview(
        &mut self,
        preview: &OperationPreview,
        expected_state: &OperationState,
    ) -> Result<(), OperationError> {
        let preview_json = serde_json::to_string(preview).map_err(json_error)?;
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sqlite_error)?;
        let changed = transaction
            .execute(
                "UPDATE operations SET state = ?2, preview_status = ?3,
                    completed_at_epoch_ms = ?4, outcome = ?5,
                    error_code = ?6, error_message = ?7, preview_json = ?8
                 WHERE operation_id = ?1 AND state = ?9",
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
                    enum_value(expected_state)?,
                ],
            )
            .map_err(sqlite_error)?;
        if changed != 1 {
            return Err(OperationError {
                code: OperationErrorCode::InvalidStateTransition,
                message: "Operation state changed unexpectedly; the transition was rejected."
                    .to_owned(),
            });
        }
        transaction
            .execute(
                "INSERT INTO operation_events (operation_id, state, recorded_at_epoch_ms, message)
                 VALUES (?1, ?2, ?3, ?4)",
                params![
                    preview.operation_id.value,
                    enum_value(&preview.state)?,
                    to_sqlite_timestamp(super::timestamp_epoch_ms()),
                    preview
                        .progress
                        .as_ref()
                        .map(|progress| progress.message.as_str()),
                ],
            )
            .map_err(sqlite_error)?;
        transaction.commit().map_err(sqlite_error)?;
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
            connection.execute_batch(&batch).map_err(sqlite_error)?;
            migrate(connection)
        }
        1 => {
            let migration = include_str!("../../migrations/0002_operation_execution_states.sql");
            let batch = format!("BEGIN IMMEDIATE;\n{migration}\nPRAGMA user_version = 2;\nCOMMIT;");
            connection.execute_batch(&batch).map_err(sqlite_error)?;
            migrate(connection)
        }
        2 => {
            let migration = include_str!("../../migrations/0003_operation_events.sql");
            let batch = format!("BEGIN IMMEDIATE;\n{migration}\nPRAGMA user_version = 3;\nCOMMIT;");
            connection.execute_batch(&batch).map_err(sqlite_error)?;
            migrate(connection)
        }
        3 => {
            let migration = include_str!("../../migrations/0004_update_all_operations.sql");
            let batch = format!("BEGIN IMMEDIATE;\n{migration}\nPRAGMA user_version = 4;\nCOMMIT;");
            connection.execute_batch(&batch).map_err(sqlite_error)?;
            migrate(connection)
        }
        4 => Ok(()),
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
        UpdateAllItem, UpdateAllItemState, UpdateAllPreview, UpdateAllState,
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
                installation_location: None,
                application_identifier: Some("org.example.App".to_owned()),
                architecture: Some("x86_64".to_owned()),
                branch: None,
                origin: None,
                backend_identity: None,
                installed_version: Some("1.0".to_owned()),
                installed_revision: None,
                installed_commit: None,
                proposed_version: None,
                proposed_revision: None,
                proposed_commit: None,
                preview_fingerprint: None,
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
            snap_change_id: None,
            packagekit_transaction_id: None,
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

    fn update_all_preview(operation_id: &str) -> UpdateAllPreview {
        UpdateAllPreview {
            operation_id: super::super::model::OperationId {
                value: operation_id.to_owned(),
            },
            state: UpdateAllState::AwaitingConfirmation,
            items: vec![UpdateAllItem {
                update: crate::inventory::updates::UpdateRecord {
                    installation_id: "flatpak:user:org.example.App:x86_64:stable".to_owned(),
                    application_identifier: Some("org.example.App".to_owned()),
                    package_name: Some("org.example.App".to_owned()),
                    display_name: "Example".to_owned(),
                    source: InstallationSource::Flatpak,
                    scope: InstallationScope::User,
                    installed_version: Some("1.0".to_owned()),
                    available_version: Some("2.0".to_owned()),
                    available_revision: None,
                    available_commit: Some("b".repeat(64)),
                    architecture: Some("x86_64".to_owned()),
                    available_origin: Some("flathub".to_owned()),
                    target_kind: crate::inventory::updates::UpdateTargetKind::Application,
                    status: crate::inventory::updates::UpdateAvailability::Available,
                    error: None,
                },
                state: UpdateAllItemState::Ready,
                operation_id: Some(super::super::model::OperationId {
                    value: "child-1".to_owned(),
                }),
                operation: None,
                error: None,
                remaining_pending: true,
            }],
            sources: Vec::new(),
            active_operation_id: None,
            cancellation_requested: false,
            progress: None,
            started_at_epoch_ms: Some(123),
            completed_at_epoch_ms: None,
            error: None,
        }
    }

    #[test]
    fn persists_update_all_preview_and_rejects_a_second_active_batch() {
        let path = temporary_database_path();
        let mut store = OperationStore::open(&path).expect("SQLite database");
        let batch = update_all_preview("batch-1");
        store.persist_update_all(&batch).expect("persist batch");
        let duplicate = store
            .persist_update_all(&update_all_preview("batch-2"))
            .expect_err("only one active batch");

        assert_eq!(duplicate.code, OperationErrorCode::DuplicateOperation);
        assert_eq!(
            store.get_update_all("batch-1").expect("stored batch"),
            batch
        );
        drop(store);

        let store = OperationStore::open(&path).expect("reopened SQLite database");
        assert_eq!(
            store.update_all_history(10).expect("batch history").len(),
            1
        );
        drop(store);
        clean_database(&path);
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
        store.confirm("operation-1").expect("confirm first preview");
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
    fn prevents_parallel_operations_for_multiple_launchers_from_one_rpm() {
        let path = temporary_database_path();
        let mut store = OperationStore::open(&path).expect("SQLite database");
        let mut first = preview("rpm-launcher-1", OperationState::AwaitingConfirmation);
        first.target.backend_identity = Some("example;1.0;x86_64;@System".to_owned());
        store.persist_preview(&first).expect("first preview");

        let mut second = preview("rpm-launcher-2", OperationState::AwaitingConfirmation);
        second.target.installation.value =
            "rpm:example:/usr/share/applications/example-tools.desktop".to_owned();
        second.target.backend_identity = Some("example;2.0;x86_64;updates".to_owned());
        assert_eq!(
            store
                .persist_preview(&second)
                .expect_err("same RPM target is already active")
                .code,
            OperationErrorCode::DuplicateOperation
        );
        clean_database(&path);
    }

    #[test]
    fn persists_packagekit_transaction_id_for_recovery() {
        let path = temporary_database_path();
        let mut store = OperationStore::open(&path).expect("SQLite database");
        let mut operation = preview("rpm-running", OperationState::AwaitingConfirmation);
        operation.confirmation_status = ConfirmationStatus::Confirmed;
        store.persist_preview(&operation).expect("persist preview");
        store.confirm("rpm-running").expect("confirm preview");
        store
            .begin_execution("rpm-running")
            .expect("begin execution");
        store
            .set_packagekit_transaction_id("rpm-running", "/42_abcd".to_owned())
            .expect("save PackageKit transaction ID");
        assert_eq!(
            store
                .get("rpm-running")
                .expect("operation history")
                .packagekit_transaction_id
                .as_deref(),
            Some("/42_abcd")
        );
        clean_database(&path);
    }

    #[test]
    fn snap_change_id_survives_reopen_for_restart_reconciliation() {
        let path = temporary_database_path();
        let mut store = OperationStore::open(&path).expect("SQLite database");
        let mut snap_preview = preview("snap-operation", OperationState::AwaitingConfirmation);
        snap_preview.target.source = Some(InstallationSource::Snap);
        snap_preview.target.installation.value = "snap:example".to_owned();
        store.persist_preview(&snap_preview).expect("Snap preview");
        store.confirm("snap-operation").expect("confirmation");
        store
            .begin_execution("snap-operation")
            .expect("running operation");
        store
            .set_snap_change_id("snap-operation", "42".to_owned())
            .expect("persist change ID");
        drop(store);

        let store = OperationStore::open(&path).expect("reopened SQLite database");
        let recovered = store.get("snap-operation").expect("persisted operation");
        assert_eq!(recovered.state, OperationState::Running);
        assert_eq!(recovered.snap_change_id.as_deref(), Some("42"));
        drop(store);
        clean_database(&path);
    }

    #[test]
    fn snap_operations_share_the_canonical_snap_target_for_duplicate_guard() {
        let path = temporary_database_path();
        let mut store = OperationStore::open(&path).expect("SQLite database");
        let mut first = preview("snap-operation-one", OperationState::AwaitingConfirmation);
        first.target.source = Some(InstallationSource::Snap);
        first.target.installation.value = "snap:example".to_owned();
        let mut second = preview("snap-operation-two", OperationState::AwaitingConfirmation);
        second.target.source = Some(InstallationSource::Snap);
        second.target.installation.value = "snap:example".to_owned();

        store.persist_preview(&first).expect("first Snap preview");
        store
            .confirm("snap-operation-one")
            .expect("confirm first Snap preview");
        let duplicate = store
            .persist_preview(&second)
            .expect_err("same Snap cannot have parallel operations");
        assert_eq!(duplicate.code, OperationErrorCode::DuplicateOperation);
        drop(store);
        clean_database(&path);
    }

    #[test]
    fn new_preview_supersedes_an_unconfirmed_preview_of_the_same_target() {
        let path = temporary_database_path();
        let mut store = OperationStore::open(&path).expect("SQLite database");
        store
            .persist_preview(&preview("abandoned", OperationState::AwaitingConfirmation))
            .expect("first preview");
        store
            .persist_preview(&preview("fresh", OperationState::AwaitingConfirmation))
            .expect("an abandoned preview must not block a new one");

        let abandoned = store.get("abandoned").expect("abandoned preview");
        assert_eq!(abandoned.state, OperationState::Cancelled);
        assert_eq!(abandoned.confirmation_status, ConfirmationStatus::Cancelled);
        assert_eq!(
            store.get("fresh").expect("fresh preview").state,
            OperationState::AwaitingConfirmation
        );
        drop(store);
        clean_database(&path);
    }

    #[test]
    fn update_all_cancellation_survives_a_stale_writer() {
        let path = temporary_database_path();
        let mut store = OperationStore::open(&path).expect("SQLite database");
        let mut batch = UpdateAllPreview {
            operation_id: super::super::model::OperationId {
                value: "batch-cancel".to_owned(),
            },
            state: UpdateAllState::Running,
            items: Vec::new(),
            sources: Vec::new(),
            active_operation_id: None,
            cancellation_requested: false,
            progress: None,
            started_at_epoch_ms: Some(1),
            completed_at_epoch_ms: None,
            error: None,
        };
        store.persist_update_all(&batch).expect("persist batch");

        // cancel() records the request while a child update is running.
        let mut cancelled = store.get_update_all("batch-cancel").expect("stored batch");
        cancelled.cancellation_requested = true;
        store
            .update_update_all(&mut cancelled, &UpdateAllState::Running)
            .expect("record cancellation");

        // execute() then persists progress from its older in-memory copy.
        assert!(!batch.cancellation_requested);
        store
            .update_update_all(&mut batch, &UpdateAllState::Running)
            .expect("persist progress");

        assert!(
            batch.cancellation_requested,
            "writer must observe the request"
        );
        assert!(
            store
                .get_update_all("batch-cancel")
                .expect("stored batch")
                .cancellation_requested,
            "a stale write must not clear a recorded cancellation"
        );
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

    #[test]
    fn execution_transitions_are_persisted_and_cannot_be_started_twice() {
        let path = temporary_database_path();
        let mut store = OperationStore::open(&path).expect("SQLite database");
        let mut pending = preview("operation-execution", OperationState::AwaitingConfirmation);
        pending.target.source = Some(InstallationSource::Flatpak);
        pending.target.scope = Some(InstallationScope::User);
        pending.authorization_requirement = AuthorizationRequirement::NotRequired;
        store.persist_preview(&pending).expect("preview");
        store
            .confirm("operation-execution")
            .expect("explicit confirmation");

        let running = store
            .begin_execution("operation-execution")
            .expect("first execution transition");
        assert_eq!(running.state, OperationState::Running);
        assert_eq!(
            store
                .begin_execution("operation-execution")
                .expect_err("duplicate execution")
                .code,
            OperationErrorCode::InvalidStateTransition
        );
        assert_eq!(
            store
                .cancel("operation-execution")
                .expect_err("running operation cannot be cancelled")
                .code,
            OperationErrorCode::CancellationUnsupported
        );

        let mut verifying = store
            .begin_verification(running)
            .expect("verification transition");
        verifying.state = OperationState::Completed;
        verifying.result = Some(super::super::model::OperationResult {
            outcome: OperationOutcome::Succeeded,
            completed_at_epoch_ms: Some(456),
            message: Some("Verified".to_owned()),
            error: None,
        });
        verifying.completed_at_epoch_ms = Some(456);
        store.finish(verifying).expect("completion persisted");

        assert_eq!(
            store
                .get("operation-execution")
                .expect("persisted operation")
                .state,
            OperationState::Completed
        );
        let event_count: i64 = store
            .connection
            .query_row(
                "SELECT COUNT(*) FROM operation_events WHERE operation_id = ?1",
                ["operation-execution"],
                |row| row.get(0),
            )
            .expect("state transition event count");
        assert_eq!(event_count, 5);

        drop(store);
        clean_database(&path);
    }
}
