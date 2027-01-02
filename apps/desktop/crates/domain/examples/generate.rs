use pts_domain::instruction_modules::*;
use pts_domain::*;
use schemars::schema_for;
fn main() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../..");
    std::fs::create_dir_all(root.join("schemas")).unwrap();
    macro_rules! emit {($($t:ty),*)=>{$( {let schema=schema_for!($t);std::fs::write(root.join("schemas").join(concat!(stringify!($t),".json")),format!("{}\n",serde_json::to_string_pretty(&schema).unwrap())).unwrap();} )*};}
    emit!(
        ApiError,
        Project,
        Registry,
        StorageManifest,
        Task,
        ProjectView,
        ProjectsList,
        TaskView,
        TasksList,
        ReorderTask,
        TaskOrderResult,
        ConnectProject,
        GetTask,
        ListTasks,
        CreateTask,
        UpdateTask,
        Empty,
        ProjectId,
        MutateTask,
        CopyTask,
        MoveTask,
        DashboardQuery,
        Dashboard,
        AccessProfile,
        ProfileView,
        AccessList,
        AccessCreate,
        AccessUpdate,
        AccessRevoke,
        DatabaseInfo,
        DatabasePathRequest,
        InstructionsQuery,
        InstructionsSettings,
        UpdateInstructions,
        InstructionsStatus,
        ApplyInstructions,
        BuiltinInstruction,
        InstructionBook,
        InstructionModule,
        InstructionMode,
        InstructionValue,
        GlobalInstructionBook,
        InstructionSettingsV2,
        SaveInstructionsV2,
        PreviewInstructionsV2,
        InstructionPreview,
        InstructionIntent,
        InspectInstructionsV2,
        InstructionTicket,
        InstructionInspectionStatus,
        InstructionAction,
        InstructionInspection,
        PublishInstructionsV2
    );
    let methods = root.join("schemas/methods");
    std::fs::create_dir_all(&methods).unwrap();
    macro_rules! method {($name:literal,$request:ty,$response:ty)=>{{let value=serde_json::json!({"method":$name,"params":schema_for!($request),"result":schema_for!($response),"error":schema_for!(ApiError)}); std::fs::write(methods.join(concat!($name,".json")),format!("{}\n",serde_json::to_string_pretty(&value).unwrap())).unwrap();}};}
    method!("projects.list", Empty, ProjectsList);
    method!("projects.get", ProjectId, ProjectView);
    method!("projects.connect", ConnectProject, ProjectView);
    method!("tasks.list", ListTasks, TasksList);
    method!("tasks.reorder", ReorderTask, TaskOrderResult);
    method!("tasks.get", GetTask, TaskView);
    method!("tasks.create", CreateTask, TaskView);
    method!("tasks.update", UpdateTask, TaskView);
    method!("tasks.delete", MutateTask, TaskView);
    method!("tasks.restore", MutateTask, TaskView);
    method!("tasks.copy", CopyTask, TaskView);
    method!("tasks.move", MoveTask, TaskView);
    method!("dashboard.get", DashboardQuery, Dashboard);
    method!("access.list", Empty, AccessList);
    method!("access.create", AccessCreate, ProfileView);
    method!("access.update", AccessUpdate, ProfileView);
    method!("access.revoke", AccessRevoke, ProfileView);
    method!("database.get", Empty, DatabaseInfo);
    method!("database.create", DatabasePathRequest, DatabaseInfo);
    method!("database.open", DatabasePathRequest, DatabaseInfo);
    method!("database.export", DatabasePathRequest, DatabaseInfo);
    method!("instructions.get", InstructionsQuery, InstructionsSettings);
    method!(
        "instructions.update",
        UpdateInstructions,
        InstructionsSettings
    );
    method!("instructions.status", ProjectId, InstructionsStatus);
    method!("instructions.apply", ApplyInstructions, InstructionsStatus);
    method!(
        "instructions.v2.get",
        InstructionsQuery,
        InstructionSettingsV2
    );
    method!(
        "instructions.v2.preview",
        PreviewInstructionsV2,
        InstructionPreview
    );
    method!(
        "instructions.v2.save",
        SaveInstructionsV2,
        InstructionSettingsV2
    );
    method!(
        "instructions.v2.inspect",
        InspectInstructionsV2,
        InstructionInspection
    );
    method!(
        "instructions.v2.publish",
        PublishInstructionsV2,
        InstructionInspection
    );
}
