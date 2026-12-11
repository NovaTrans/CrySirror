// SPDX-License-Identifier: MPL-2.0
//! Lists a database's types (fields, data counts) or one type's values.
//!
//!     cargo run --release -p crysirror-wolf --example dbdump -- <BasicData> <DataBase|CDataBase|SysDatabase> [type]
use crysirror_wolf::data::database::{Database, Value};

fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().collect();
    let dir = std::path::Path::new(&a[1]);
    let db = Database::parse(&std::fs::read(dir.join(format!("{}.project", a[2])))?, &std::fs::read(dir.join(format!("{}.dat", a[2])))?)?;
    match a.get(3).map(|s| s.parse::<usize>()).transpose()? {
        None => {
            for (i, t) in db.types.iter().enumerate() {
                let fields: Vec<&str> = t.fields.iter().take(8).map(|f| f.name.as_str()).collect();
                println!("{i:3} {} — {} fields {:?}…, {} data", t.name, t.fields.len(), fields, t.data.len());
            }
        }
        Some(ti) => {
            let t = &db.types[ti];
            for (d, datum) in t.data.iter().enumerate().take(400) {
                let vals: Vec<String> = (0..t.fields.len()).filter_map(|f| t.value(d, f).map(|v| match v { Value::Int(i) => format!("{}={i}", t.fields[f].name), Value::Str(s) => format!("{}={s:?}", t.fields[f].name) })).collect();
                println!("{d:4} {} {}", datum.name, vals.join(" "));
            }
        }
    }
    Ok(())
}
