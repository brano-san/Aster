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

#[test]
fn foreign_templates_stay_literal_and_identifier_defaults_expand() {
    let text = "{{.Name}} {{ json . }} {{name:x}} {{name}} {{1x}} {{ name }}";
    let form = Form::new(None, Invocation::Paste { text: text.into(), run: false });
    assert_eq!(form.fields, [("name".to_owned(), "x".to_owned())]);
    assert_eq!(form.expand(text), "{{.Name}} {{ json . }} x x {{1x}} {{ name }}");
}
