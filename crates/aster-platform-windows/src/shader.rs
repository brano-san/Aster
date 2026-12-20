use windows::core::{s, PCSTR};
use windows::Win32::Graphics::Direct3D::{ID3DBlob, ID3DInclude};
use windows::Win32::Graphics::Direct3D::Fxc::{D3DCompile, D3DCOMPILE_OPTIMIZATION_LEVEL3};

fn bytes(blob: &ID3DBlob) -> Result<&[u8], String> {
    let len = unsafe { blob.GetBufferSize() };
    let data = unsafe { blob.GetBufferPointer() };
    if len == 0 || len > isize::MAX as usize || data.is_null() {
        return Err("invalid shader blob".into());
    }
    Ok(unsafe { std::slice::from_raw_parts(data.cast(), len) })
}

pub(super) fn compile(source: &str, entry: PCSTR, target: PCSTR) -> Result<Vec<u8>, String> {
    let (mut code, mut diagnostics) = (None, None);
    let result = unsafe {
        D3DCompile(source.as_ptr().cast(), source.len(), s!("ui.hlsl"), None, None::<&ID3DInclude>,
            entry, target, D3DCOMPILE_OPTIMIZATION_LEVEL3, 0, &mut code, Some(&mut diagnostics))
    };
    if let Err(error) = result {
        if let Some(log) = diagnostics {
            return Err(String::from_utf8_lossy(bytes(&log)?).trim_end_matches('\0').to_owned());
        }
        return Err(error.to_string());
    }
    Ok(bytes(&code.ok_or("missing shader bytecode")?)?.to_vec())
}

#[cfg(test)]
#[path = "../test/shader.rs"]
mod tests;
