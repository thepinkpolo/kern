use kern_project::{categorize_file, language_for_path};

#[test]
fn zig_files_are_detected_as_source() {
    assert_eq!(language_for_path("src/main.zig").as_deref(), Some("zig"));
    assert_eq!(language_for_path("build.ZIG").as_deref(), Some("zig"));
    assert_eq!(
        language_for_path("some/dir/file.zig").as_deref(),
        Some("zig")
    );
    assert_eq!(categorize_file("src/main.zig"), "source");
    assert_eq!(categorize_file("tools\\build.zig"), "source");
}

#[test]
fn nearby_extensions_keep_their_existing_classification() {
    assert_eq!(language_for_path("notes.ziggy"), None);
    assert_eq!(categorize_file("data.ziggy"), "other");
    assert_eq!(language_for_path("README.md").as_deref(), Some("markdown"));
    assert_eq!(categorize_file("src/main.rs"), "source");
}
