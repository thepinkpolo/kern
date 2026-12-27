use kern_coordination::lock_resource;

#[test]
fn file_prefix_is_case_insensitive_and_canonical() {
    assert_eq!(lock_resource("FILE:.\\src\\lib.rs"), "file:src/lib.rs");
    assert_eq!(lock_resource("  File:./a/b.rs  "), "file:a/b.rs");
    assert_eq!(lock_resource("fIlE:///src/main.rs"), "file:src/main.rs");
    assert_eq!(lock_resource("FILE:"), "file:");
    assert_eq!(lock_resource("file:src\\lib.rs"), "file:src/lib.rs");
}

#[test]
fn other_resource_namespaces_are_only_trimmed() {
    assert_eq!(lock_resource("  TASK:task_123  "), "TASK:task_123");
    assert_eq!(lock_resource("  repo:root  "), "repo:root");
    assert_eq!(lock_resource("module:Foo"), "module:Foo");
}
