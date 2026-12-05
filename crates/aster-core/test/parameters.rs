use super::*;

#[test]
fn placeholders_share_fields_across_steps_and_substitute_once() {
    let mut form = Form::new(Some(1), Invocation::Macro(vec!["{{dir:/tmp}} {{name}}".into(), "{{dir}} {{name:test}}".into()]));
    assert_eq!(form.fields, [("dir".to_owned(), "/tmp".to_owned()), ("name".to_owned(), String::new())]);
    form.edit("{{name}}");
    form.active = 1;
    form.edit("target");
    assert_eq!(form.expand("cd {{dir}} && run {{name}} {{ }}"), "cd {{name}} && run target {{ }}");
}
