use serde::{Deserialize, Serialize};

use crate::inventory::model::{InstallationScope, InstallationSource};
use crate::inventory::updates::{UpdateRecord, UpdateSourceStatus};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperationId {
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallationIdentity {
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperationTarget {
    pub installation: InstallationIdentity,
    pub display_name: Option<String>,
    pub source: Option<InstallationSource>,
    pub scope: Option<InstallationScope>,
    #[serde(default)]
    pub installation_location: Option<String>,
    #[serde(default)]
    pub application_identifier: Option<String>,
    #[serde(default)]
    pub architecture: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub origin: Option<String>,
    #[serde(default)]
    pub backend_identity: Option<String>,
    #[serde(default)]
    pub installed_version: Option<String>,
    #[serde(default)]
    pub installed_revision: Option<String>,
    #[serde(default)]
    pub installed_commit: Option<String>,
    #[serde(default)]
    pub proposed_version: Option<String>,
    #[serde(default)]
    pub proposed_revision: Option<String>,
    #[serde(default)]
    pub proposed_commit: Option<String>,
    #[serde(default)]
    pub preview_fingerprint: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationType {
    Update,
    Uninstall,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationState {
    Preparing,
    ValidatingTarget,
    PreviewReady,
    AwaitingConfirmation,
    AwaitingAuthorization,
    Approved,
    Running,
    VerifyingResult,
    Completed,
    Failed,
    Cancelled,
    PartiallyCompleted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreviewStatus {
    Complete,
    Incomplete,
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PackageChangeKind {
    Install,
    Update,
    Downgrade,
    Remove,
    Reinstall,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AffectedPackage {
    pub package_name: String,
    pub architecture: Option<String>,
    pub installed_version: Option<String>,
    pub proposed_version: Option<String>,
    pub change: PackageChangeKind,
    pub is_target: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiskSpaceImpact {
    pub download_bytes: Option<i64>,
    pub installed_delta_bytes: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationWarningCode {
    IncompletePreview,
    MetadataMayBeStale,
    DependenciesNotResolved,
    UserDataRetention,
    SharedFileRisk,
    /// The removal also takes applications the user can see. The warning's
    /// message is the list of their names, and confirming needs a second yes.
    AlsoRemovesApplications,
    HumanReadablePreview,
    AuthorizationUnavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WarningSeverity {
    Information,
    Caution,
    Critical,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperationWarning {
    pub code: OperationWarningCode,
    pub severity: WarningSeverity,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthorizationRequirement {
    NotRequired,
    PolkitRequired,
    PolkitUnavailable,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfirmationStatus {
    NotApplicable,
    Pending,
    Confirmed,
    Rejected,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperationProgress {
    pub completed: Option<u64>,
    pub total: Option<u64>,
    pub percent: Option<u8>,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationOutcome {
    Succeeded,
    Failed,
    Cancelled,
    Partial,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationErrorCode {
    InvalidTarget,
    DuplicateOperation,
    NoActionNeeded,
    PreviewUnsupported,
    PreviewIncomplete,
    PreviewFailed,
    DependencyResolutionFailed,
    BackendUnavailable,
    InvalidStateTransition,
    PersistenceFailed,
    AuthorizationUnavailable,
    AuthorizationDenied,
    TransactionConflict,
    TransactionCancelled,
    ExecutionDisabled,
    CancellationUnsupported,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperationError {
    pub code: OperationErrorCode,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperationResult {
    pub outcome: OperationOutcome,
    pub completed_at_epoch_ms: Option<u64>,
    pub message: Option<String>,
    pub error: Option<OperationError>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperationPreview {
    pub operation_id: OperationId,
    pub operation_type: OperationType,
    pub target: OperationTarget,
    pub state: OperationState,
    pub preview_status: PreviewStatus,
    pub affected_packages: Vec<AffectedPackage>,
    pub dependencies_added: Vec<AffectedPackage>,
    pub dependencies_removed: Vec<AffectedPackage>,
    pub dependency_effects_complete: bool,
    pub disk_space_impact: Option<DiskSpaceImpact>,
    pub warnings: Vec<OperationWarning>,
    pub authorization_requirement: AuthorizationRequirement,
    pub confirmation_status: ConfirmationStatus,
    pub progress: Option<OperationProgress>,
    pub result: Option<OperationResult>,
    pub error: Option<OperationError>,
    #[serde(default)]
    pub snap_change_id: Option<String>,
    #[serde(default)]
    pub packagekit_transaction_id: Option<String>,
    #[serde(skip)]
    pub preview_text: Option<String>,
    pub started_at_epoch_ms: Option<u64>,
    pub completed_at_epoch_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperationHistoryEntry {
    pub operation_id: OperationId,
    pub operation_type: OperationType,
    pub target_installation: InstallationIdentity,
    pub target_display_name: Option<String>,
    pub source: Option<InstallationSource>,
    pub scope: Option<InstallationScope>,
    pub state: OperationState,
    pub started_at_epoch_ms: Option<u64>,
    pub completed_at_epoch_ms: Option<u64>,
    pub outcome: Option<OperationOutcome>,
    pub error: Option<OperationError>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperationCommandResult {
    pub operation_id: OperationId,
    pub state: Option<OperationState>,
    pub error: Option<OperationError>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateAllCommandResult {
    pub operation_id: OperationId,
    pub state: Option<UpdateAllState>,
    pub error: Option<OperationError>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperationHistorySnapshot {
    pub entries: Vec<OperationHistoryEntry>,
    #[serde(default)]
    pub update_all: Vec<UpdateAllPreview>,
    pub error: Option<OperationError>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateAllState {
    Preparing,
    AwaitingConfirmation,
    Approved,
    Running,
    Completed,
    PartiallyCompleted,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateAllItemState {
    Preparing,
    Ready,
    UpToDate,
    Unsupported,
    CheckFailed,
    Succeeded,
    Failed,
    Cancelled,
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateAllItem {
    pub update: UpdateRecord,
    pub state: UpdateAllItemState,
    pub operation_id: Option<OperationId>,
    pub operation: Option<OperationPreview>,
    pub error: Option<OperationError>,
    pub remaining_pending: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateAllPreview {
    pub operation_id: OperationId,
    pub state: UpdateAllState,
    pub items: Vec<UpdateAllItem>,
    pub sources: Vec<UpdateSourceStatus>,
    pub active_operation_id: Option<OperationId>,
    pub cancellation_requested: bool,
    pub progress: Option<OperationProgress>,
    pub started_at_epoch_ms: Option<u64>,
    pub completed_at_epoch_ms: Option<u64>,
    pub error: Option<OperationError>,
}
