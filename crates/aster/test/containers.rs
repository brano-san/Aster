use super::*;

#[test]
fn container_rows_use_verified_ids_and_keep_names_out_of_shell_arguments() {
    let output = "ab1234567890\tdev environment\r\nab1234567890\tduplicate\n--privileged\tignored\nbad\n012345abcdef\tsecond";
    let rows = profiles("engine", "/bin/runtime", output);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].name, "dev environment");
    assert_eq!(rows[0].id, "container:engine:ab1234567890");
    assert_eq!(rows[0].command, "/bin/runtime");
    assert_eq!(rows[0].args, ["exec", "-it", "ab1234567890", "sh", "-c", SHELL]);
    assert!(rows[0].builtin);
    assert_ne!(rows[0].id, profiles("another", "/bin/runtime", output)[0].id);
}
