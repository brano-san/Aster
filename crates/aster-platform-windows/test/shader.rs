use super::*;

#[test]
fn shader_blob_preserves_bytes_and_diagnostics() {
    let source = include_str!("../shaders/ui.hlsl");
    let vs = compile(source, s!("vs_main"), s!("vs_5_0")).unwrap();
    let ps = compile(source, s!("ps_main"), s!("ps_5_0")).unwrap();
    assert_eq!(vs, include_bytes!(concat!(env!("OUT_DIR"), "/ui_vs.cso")).as_slice());
    assert_eq!(ps, include_bytes!(concat!(env!("OUT_DIR"), "/ui_ps.cso")).as_slice());
    let error = compile("invalid shader", s!("main"), s!("ps_5_0")).unwrap_err();
    assert!(error.contains("error"), "{error}");
    let warning = "float4 main() : SV_Target { float x = float2(1,2); return x; }";
    assert!(!compile(warning, s!("main"), s!("ps_5_0")).unwrap().is_empty());
}
