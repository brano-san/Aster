use crate::client::Request;
use crate::destination::{Destination, try_resolve_file};
use aster_proto::ssh::SshProxy;

const MAX_JUMPS: usize = 8;

pub(crate) async fn jumps(target: &Destination, request: &Request, diagnostic: fn(&aster_proto::ssh_diagnostic::Diagnostic) -> String) -> Result<Vec<Destination>, String> {
    if !matches!(target.proxy, Some(SshProxy::Jump { .. })) && target.proxy_jump.is_empty() { return Ok(Vec::new()); }
    let req = request.clone();
    let target = target.clone();
    crate::file_work::run(move || {
        let term = req.env_term.as_deref().unwrap_or("xterm-256color");
        let resolve = |spec: &str, profile: &_| try_resolve_file(spec, &req.ssh_dir, &req.home, term, profile)
            .map_err(|e| format!("{}: {e}", req.ssh_dir.join("config").display()));
        let mut hops = Vec::new();
        loop {
            let dest = hops.last().unwrap_or(&target);
            let jump = matches!(dest.proxy, Some(SshProxy::Jump { .. }));
            if !jump && dest.proxy_jump.is_empty() { break; }
            if hops.len() + dest.proxy_jump.len().max(1) > MAX_JUMPS {
                return Err(diagnostic(&aster_proto::ssh_diagnostic::Diagnostic::Jumps));
            }
            let via = if let Some(SshProxy::Jump { profile }) = &dest.proxy {
                let (spec, options) = req.jump_profiles.get(profile).ok_or_else(|| format!("SSH jump profile '{profile}' was not found"))?;
                resolve(spec, options)?
            } else {
                let (last, rest) = dest.proxy_jump.split_last().unwrap();
                let mut via = resolve(last, &Default::default())?;
                if !rest.is_empty() { via.proxy_jump = rest.to_vec(); }
                via
            };
            if !via.user.trim().is_empty() { via.checked_proxy_command()?; }
            hops.push(via);
        }
        hops.reverse();
        Ok(hops)
    }).await?
}
