use crate::host::persistent::SessionInfo;
use crate::host::PROTOCOL_VERSION;
use std::io::{self, Read, Write};

pub const MAX_SESSIONS: usize = 240;
const MAX_REPLAY: usize = 2*1024*1024;
pub(crate) const MAX_TOTAL: usize = 128*1024*1024;

#[derive(Debug,PartialEq,Eq)]
pub struct Session {
    pub info: SessionInfo,
    pub replay: Vec<u8>,
    pub startup: String,
}

pub struct Bundle {
    pub next: u64,
    pub token: String,
    pub sessions: Vec<Session>,
}

fn invalid() -> io::Error { io::Error::new(io::ErrorKind::InvalidData,"invalid terminal host handover") }

fn put(w: &mut impl Write,data: &[u8],limit: usize) -> io::Result<()> {
    if data.len() > limit { return Err(invalid()); }
    w.write_all(&(data.len() as u32).to_le_bytes())?;
    w.write_all(data)
}

fn read<const N: usize>(r: &mut impl Read) -> io::Result<[u8;N]> { let mut buf = [0;N]; r.read_exact(&mut buf)?; Ok(buf) }

fn bytes(r: &mut impl Read,limit: usize) -> io::Result<Vec<u8>> {
    let n = u32::from_le_bytes(read(r)?) as usize;
    if n > limit { return Err(invalid()); }
    let mut v = vec![0;n]; r.read_exact(&mut v)?; Ok(v)
}

fn string(r: &mut impl Read,limit: usize) -> io::Result<String> { String::from_utf8(bytes(r,limit)?).map_err(|_| invalid()) }

impl Bundle {
    pub fn write(&self, w: &mut impl Write) -> io::Result<()> {
        if self.sessions.len() > MAX_SESSIONS || self.token.len() != 64 || !self.token.bytes().all(|b| b.is_ascii_hexdigit()) { return Err(invalid()); }
        w.write_all(b"ASTH")?;
        w.write_all(&[PROTOCOL_VERSION])?;
        w.write_all(&self.next.to_le_bytes())?;
        w.write_all(self.token.as_bytes())?;
        w.write_all(&(self.sessions.len() as u32).to_le_bytes())?;
        let mut budget = MAX_TOTAL;
        for session in &self.sessions {
            let info = &session.info;
            w.write_all(&info.id.to_le_bytes())?; w.write_all(&info.pid.to_le_bytes())?;
            w.write_all(&info.cols.to_le_bytes())?; w.write_all(&info.rows.to_le_bytes())?;
            put(w,info.title.as_bytes(),16384)?; put(w,info.cwd.as_bytes(),65536)?; put(w,session.startup.as_bytes(),65536)?;
            put(w,&session.replay,MAX_REPLAY.min(budget))?;
            budget -= session.replay.len();
        }
        if self.sessions.iter().any(|s| s.info.profile_id.is_some()) {
            w.write_all(b"P")?;
            for session in &self.sessions { put(w, session.info.profile_id.as_deref().unwrap_or_default().as_bytes(), 16384)?; }
        }
        Ok(())
    }

    pub fn read(r: &mut impl Read) -> io::Result<Self> {
        if &read::<4>(r)? != b"ASTH" || read::<1>(r)? != [PROTOCOL_VERSION] { return Err(io::ErrorKind::Unsupported.into()); }
        let next = u64::from_le_bytes(read(r)?);
        let token = String::from_utf8(read::<64>(r)?.to_vec()).map_err(|_| invalid())?;
        if !token.bytes().all(|b| b.is_ascii_hexdigit()) { return Err(invalid()); }
        let count = u32::from_le_bytes(read(r)?) as usize;
        if count > MAX_SESSIONS { return Err(invalid()); }
        let mut sessions = Vec::with_capacity(count);
        let mut ids = std::collections::HashSet::new();
        let mut budget = MAX_TOTAL;
        for _ in 0..count {
            let id = u64::from_le_bytes(read(r)?);
            let pid = u32::from_le_bytes(read(r)?);
            let cols = u16::from_le_bytes(read(r)?);
            let rows = u16::from_le_bytes(read(r)?);
            if pid <= 1 || pid > i32::MAX as u32 || cols == 0 || rows == 0 || !ids.insert(id) || id == next { return Err(invalid()); }
            let title = string(r,16384)?; let cwd = string(r,65536)?; let startup = string(r,65536)?;
            let replay = bytes(r,MAX_REPLAY.min(budget))?;
            budget -= replay.len();
            sessions.push(Session { info: SessionInfo {id,pid,cols,rows,title,cwd,profile_id:None},startup,replay });
        }
        let mut extension = [0];
        if r.read(&mut extension)? != 0 {
            if extension != *b"P" { return Err(invalid()); }
            for session in &mut sessions { session.info.profile_id = Some(string(r, 16384)?).filter(|id| !id.is_empty()); }
            if r.read(&mut extension)? != 0 { return Err(invalid()); }
        }
        Ok(Self { next,token,sessions })
    }
}

#[cfg(test)]
#[path = "../test/host_transfer.rs"]
mod tests;
