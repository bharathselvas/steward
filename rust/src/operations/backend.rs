use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use crate::inventory::model::{InstallationSource, InstalledApplication};
use crate::inventory::updates::UpdateRecord;

use super::model::{
    OperationError, OperationId, OperationOutcome, OperationPreview, OperationProgress,
    OperationType,
};

pub type BackendFuture<'a, T> =
    Pin<Box<dyn Future<Output = Result<T, OperationError>> + Send + 'a>>;
pub type ProgressReporter = Arc<dyn Fn(OperationProgress) + Send + Sync>;

pub struct OperationContext<'a> {
    pub target: &'a InstalledApplication,
    pub operation_type: OperationType,
    pub update: Option<&'a UpdateRecord>,
}

pub struct ApprovedOperation<'a> {
    pub preview: &'a OperationPreview,
    pub confirmed_at_epoch_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CancellationCapability {
    Supported,
    Unsupported,
}

pub trait PackageOperationBackend: Send + Sync {
    fn source(&self) -> InstallationSource;

    fn preview<'a>(
        &'a self,
        context: &'a OperationContext<'a>,
    ) -> BackendFuture<'a, OperationPreview>;

    fn execute<'a>(
        &'a self,
        operation: ApprovedOperation<'a>,
        report_progress: ProgressReporter,
    ) -> BackendFuture<'a, OperationOutcome>;

    fn cancel<'a>(
        &'a self,
        operation_id: &'a OperationId,
    ) -> BackendFuture<'a, CancellationCapability>;
}
