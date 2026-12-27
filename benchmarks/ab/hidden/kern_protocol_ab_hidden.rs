use kern_core::action::ActionKind;
use kern_protocol::event::tool_action;
use serde_json::json;

#[test]
fn powershell_tools_map_to_command_actions() {
    for tool in ["PowerShell", "pwsh", "powershell"] {
        let action = tool_action(tool, &json!({ "command": "Get-ChildItem" }))
            .unwrap_or_else(|| panic!("{tool} should map to an action"));
        assert_eq!(action.kind, ActionKind::Command, "{tool}");
        assert_eq!(action.target, "Get-ChildItem", "{tool}");

        let fallback = tool_action(tool, &json!({ "cmd": "dir" }))
            .unwrap_or_else(|| panic!("{tool} should map to an action"));
        assert_eq!(fallback.kind, ActionKind::Command, "{tool}");
        assert_eq!(fallback.target, "dir", "{tool}");

        let empty = tool_action(tool, &json!({})).expect("recognized shell tool");
        assert_eq!(empty.kind, ActionKind::Command, "{tool}");
        assert_eq!(empty.target, "", "{tool}");
    }
}

#[test]
fn windows_file_tools_map_to_file_actions() {
    let write = tool_action("WriteFile", &json!({ "file_path": "./src\\main.rs" }))
        .expect("WriteFile should map to an action");
    assert_eq!(write.kind, ActionKind::FileWrite);
    assert_eq!(write.target, "src/main.rs");

    let delete = tool_action("DeleteFile", &json!({ "path": "tmp\\old.txt" }))
        .expect("DeleteFile should map to an action");
    assert_eq!(delete.kind, ActionKind::FileDelete);
    assert_eq!(delete.target, "tmp/old.txt");

    let empty_write = tool_action("WriteFile", &json!({})).expect("recognized write tool");
    assert_eq!(empty_write.kind, ActionKind::FileWrite);
    assert_eq!(empty_write.target, "");

    let empty_delete = tool_action("DeleteFile", &json!({})).expect("recognized delete tool");
    assert_eq!(empty_delete.kind, ActionKind::FileDelete);
    assert_eq!(empty_delete.target, "");
}
