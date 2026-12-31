//! 只保存可从快照重建的结果。两端都用外键，删除任一历史记录时不留下另一端的路径副本。
use super::{Connection, Db, Serialize, Snapshot, params};
use ring::digest::{Context, Digest, SHA256, digest};
use serde::de::DeserializeOwned;

const MAX_JSON: usize = 24 * 1024 * 1024;
const MAX_COMPRESSED: usize = 4 * 1024 * 1024;

pub(crate) struct Key {
    first: (i64, u32),
    last: (i64, u32),
    kind: String,
    inputs: Vec<u8>,
}

impl Key {
    pub fn history(conn: &Connection, first: &Snapshot, last: &Snapshot) -> Option<Self> {
        // 发布第三份时第二份不再是当前快照，原来两份的比较依据没有改变。
        let mut a = first.clone();
        let mut b = last.clone();
        a.current = false;
        b.current = false;
        let left = super::files::file(conn, a.id).ok()?;
        let right = super::files::file(conn, b.id).ok()?;
        Self::new(first, last, "growth-v1", (a, b, left, right))
    }

    pub fn new(
        first: &Snapshot,
        last: &Snapshot,
        kind: &str,
        inputs: impl Serialize,
    ) -> Option<Self> {
        // 软件位置和用户规则只参与比对，不将清单或设置另存到结果表。
        let bytes = serde_json::to_vec(&(env!("CARGO_PKG_VERSION"), kind, inputs)).ok()?;
        Some(Self {
            first: (first.id, first.revision),
            last: (last.id, last.revision),
            kind: kind.into(),
            inputs: digest(&SHA256, &bytes).as_ref().to_vec(),
        })
    }

    fn checksum(&self, data: &[u8]) -> Digest {
        let mut hash = Context::new(&SHA256);
        hash.update(&self.inputs);
        hash.update(data);
        hash.finish()
    }

    pub fn load<T: DeserializeOwned>(&self, conn: &Connection) -> Option<T> {
        // 旧库、损坏的数据和超出预算的结果都走原计算，绝不使用截断数据。
        let (sum, data): (Vec<u8>, Vec<u8>) = conn
            .query_row(
                "SELECT checksum,data FROM main.snapshot_result
             WHERE first=?1 AND last=?2 AND kind=?3 AND inputs=?4
               AND length(checksum)=32 AND length(data)<=?5",
                params![
                    self.first.0,
                    self.last.0,
                    self.kind,
                    self.inputs,
                    MAX_COMPRESSED
                ],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .ok()?;
        if self.checksum(&data).as_ref() != sum {
            return None;
        }
        let json = miniz_oxide::inflate::decompress_to_vec_with_limit(&data, MAX_JSON).ok()?;
        serde_json::from_slice(&json).ok()
    }

    pub(crate) fn pack(self, result: &impl Serialize) -> Option<Packed> {
        let json = serde_json::to_vec(result).ok()?;
        if json.len() > MAX_JSON {
            return None;
        }
        let data = miniz_oxide::deflate::compress_to_vec(&json, 1);
        if data.len() > MAX_COMPRESSED {
            return None;
        }
        Some(Packed { key: self, data })
    }

    pub fn save(self, db: &Db, result: &impl Serialize) {
        let Some(packed) = self.pack(result) else { return };
        // 比较使用独立只读事务。事务结束后由原写队列复核两份修订号，失败不影响本次结果。
        let _ = db.call(move |conn| packed.store(conn));
    }
}

pub(crate) struct Packed {
    key: Key,
    data: Vec<u8>,
}

impl Packed {
    pub(crate) fn store(self, conn: &Connection) -> crate::model::Result<()> {
        let Self { key, data } = self;
        let sum = key.checksum(&data);
        let n = conn.execute(
            "INSERT OR REPLACE INTO main.snapshot_result(first,last,kind,inputs,checksum,data)
             SELECT a.id,b.id,?5,?6,?7,?8 FROM main.snapshot a,main.snapshot b
             WHERE a.id=?1 AND a.revision=?2 AND b.id=?3 AND b.revision=?4
               AND a.state='complete' AND b.state='complete' AND (a.id<>b.id OR a.current=1)",
            params![key.first.0, key.first.1, key.last.0, key.last.1,
                    key.kind, key.inputs, sum.as_ref(), data],
        )?;
        if n != 1 {
            return Err(crate::model::Error::new("snapshot_stale", "快照在保存结果前已变化"));
        }
        Ok(())
    }
}
