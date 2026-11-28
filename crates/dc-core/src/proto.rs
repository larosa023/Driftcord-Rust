//! Just enough protobuf reading to get server folders out of the
//! `user_settings_proto` blob Discord sends in READY.

use crate::model::Snowflake;
use base64::Engine;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Folder {
    /// None = a server that isn't in a folder.
    pub id: Option<i64>,
    pub name: Option<String>,
    pub color: Option<u32>,
    pub guilds: Vec<Snowflake>,
}

struct Reader<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Reader<'a> {
    fn varint(&mut self) -> Option<u64> {
        let mut v = 0u64;
        for shift in (0..64).step_by(7) {
            let byte = *self.b.get(self.i)?;
            self.i += 1;
            v |= ((byte & 0x7f) as u64) << shift;
            if byte & 0x80 == 0 {
                return Some(v);
            }
        }
        None
    }

    /// (field number, wire type, payload)
    fn field(&mut self) -> Option<(u64, u8, &'a [u8], u64)> {
        if self.i >= self.b.len() {
            return None;
        }
        let key = self.varint()?;
        let (num, wt) = (key >> 3, (key & 7) as u8);
        match wt {
            0 => {
                let v = self.varint()?;
                Some((num, 0, &[], v))
            }
            1 => {
                let s = self.b.get(self.i..self.i + 8)?;
                self.i += 8;
                Some((num, 1, s, u64::from_le_bytes(s.try_into().ok()?)))
            }
            2 => {
                let len = self.varint()? as usize;
                let s = self.b.get(self.i..self.i + len)?;
                self.i += len;
                Some((num, 2, s, 0))
            }
            5 => {
                let s = self.b.get(self.i..self.i + 4)?;
                self.i += 4;
                Some((num, 5, s, u32::from_le_bytes(s.try_into().ok()?) as u64))
            }
            _ => None,
        }
    }
}

fn fields(b: &[u8]) -> Vec<(u64, u8, &[u8], u64)> {
    let mut r = Reader { b, i: 0 };
    let mut out = Vec::new();
    while let Some(f) = r.field() {
        out.push(f);
    }
    out
}

/// Value inside a google.protobuf wrapper message (field 1).
fn wrapped(b: &[u8]) -> Option<(u64, &[u8])> {
    fields(b).into_iter().find(|f| f.0 == 1).map(|f| (f.3, f.2))
}

/// Parse folders from the base64 `user_settings_proto` (PreloadedUserSettings).
pub fn guild_folders(b64: &str) -> Vec<Folder> {
    let Ok(raw) = base64::engine::general_purpose::STANDARD.decode(b64) else { return vec![] };
    let Some(gf) = fields(&raw).into_iter().find(|f| f.0 == 14 && f.1 == 2) else { return vec![] };
    let mut out = Vec::new();
    for f in fields(gf.2).into_iter().filter(|f| f.0 == 1 && f.1 == 2) {
        let mut folder = Folder::default();
        for g in fields(f.2) {
            match (g.0, g.1) {
                (1, 2) => folder.guilds.extend(g.2.chunks_exact(8).map(|c| Snowflake(u64::from_le_bytes(c.try_into().unwrap())))),
                (1, 1) => folder.guilds.push(Snowflake(g.3)),
                (2, 2) => folder.id = wrapped(g.2).map(|v| v.0 as i64),
                (3, 2) => folder.name = wrapped(g.2).map(|v| String::from_utf8_lossy(v.1).to_string()).filter(|n| !n.is_empty()),
                (4, 2) => folder.color = wrapped(g.2).map(|v| v.0 as u32),
                _ => {}
            }
        }
        if !folder.guilds.is_empty() {
            out.push(folder);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn varint(mut v: u64, out: &mut Vec<u8>) {
        loop {
            let b = (v & 0x7f) as u8;
            v >>= 7;
            if v == 0 {
                out.push(b);
                return;
            }
            out.push(b | 0x80);
        }
    }
    fn ld(num: u64, payload: &[u8], out: &mut Vec<u8>) {
        varint(num << 3 | 2, out);
        varint(payload.len() as u64, out);
        out.extend_from_slice(payload);
    }

    #[test]
    fn parses_folders() {
        // folder 1: two guilds, id 7, name "Games", color 0xff0000
        let mut f1 = Vec::new();
        let ids: Vec<u8> = [10u64, 11].iter().flat_map(|g| g.to_le_bytes()).collect();
        ld(1, &ids, &mut f1);
        let mut w = Vec::new();
        varint(1 << 3, &mut w);
        varint(7, &mut w);
        ld(2, &w, &mut f1);
        let mut n = Vec::new();
        ld(1, b"Games", &mut n);
        ld(3, &n, &mut f1);
        let mut col = Vec::new();
        varint(1 << 3, &mut col);
        varint(0xff0000, &mut col);
        ld(4, &col, &mut f1);
        // folder 2: a lone guild
        let mut f2 = Vec::new();
        ld(1, &12u64.to_le_bytes(), &mut f2);
        let mut gf = Vec::new();
        ld(1, &f1, &mut gf);
        ld(1, &f2, &mut gf);
        let mut top = Vec::new();
        varint(1 << 3, &mut top); // unrelated field 1 varint
        varint(5, &mut top);
        ld(14, &gf, &mut top);
        let b64 = base64::engine::general_purpose::STANDARD.encode(top);
        let folders = guild_folders(&b64);
        assert_eq!(folders.len(), 2);
        assert_eq!(folders[0], Folder { id: Some(7), name: Some("Games".into()), color: Some(0xff0000), guilds: vec![Snowflake(10), Snowflake(11)] });
        assert_eq!(folders[1].id, None);
        assert_eq!(folders[1].guilds, vec![Snowflake(12)]);
    }
}
