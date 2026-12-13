#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperatingSystemInfo {
    pub family: String,
    pub architecture: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackendStatus {
    pub application_name: String,
    pub status: String,
    pub operating_system: OperatingSystemInfo,
}

pub fn backend_status() -> BackendStatus {
    BackendStatus {
        application_name: "Steward".to_owned(),
        status: "ready".to_owned(),
        operating_system: OperatingSystemInfo {
            family: std::env::consts::OS.to_owned(),
            architecture: std::env::consts::ARCH.to_owned(),
        },
    }
}

pub async fn installed_applications() -> crate::inventory::InventorySnapshot {
    crate::inventory::discover().await
}

pub async fn check_for_updates() -> crate::inventory::UpdateSnapshot {
    crate::inventory::check_for_updates().await
}

pub async fn preview_operation(
    installation_id: String,
    operation_type: crate::operations::OperationType,
) -> crate::operations::OperationPreview {
    crate::operations::preview_operation(installation_id, operation_type).await
}

pub fn confirm_operation(operation_id: String) -> crate::operations::OperationCommandResult {
    crate::operations::confirm_operation(operation_id)
}

pub async fn cancel_operation(operation_id: String) -> crate::operations::OperationCommandResult {
    crate::operations::cancel_operation(operation_id).await
}

pub fn operation_history() -> crate::operations::OperationHistorySnapshot {
    crate::operations::operation_history(100)
}

pub async fn execute_operation(operation_id: String) -> crate::operations::OperationPreview {
    crate::operations::execute_operation(operation_id).await
}

pub fn operation_status(operation_id: String) -> crate::operations::OperationPreview {
    crate::operations::operation_status(operation_id)
}

pub async fn preview_update_all() -> crate::operations::UpdateAllPreview {
    crate::operations::preview_update_all().await
}

pub fn update_all_status(operation_id: String) -> crate::operations::UpdateAllPreview {
    crate::operations::update_all_status(operation_id)
}

pub fn confirm_update_all(operation_id: String) -> crate::operations::UpdateAllCommandResult {
    crate::operations::confirm_update_all(operation_id)
}

pub async fn cancel_update_all(operation_id: String) -> crate::operations::UpdateAllCommandResult {
    crate::operations::cancel_update_all(operation_id).await
}

pub async fn execute_update_all(operation_id: String) -> crate::operations::UpdateAllPreview {
    crate::operations::execute_update_all(operation_id).await
}

pub async fn recover_interrupted_operations() -> crate::operations::OperationHistorySnapshot {
    crate::operations::recover_interrupted_operations().await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_steward_backend_and_host_platform() {
        let response = backend_status();

        assert_eq!(response.application_name, "Steward");
        assert_eq!(response.status, "ready");
        assert_eq!(response.operating_system.family, std::env::consts::OS);
        assert_eq!(
            response.operating_system.architecture,
            std::env::consts::ARCH
        );
    }
}
