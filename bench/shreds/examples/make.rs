//! Writes a `.shreds` file next to every `.entries` file of bench/inputs.

use std::{fs, path::Path};

#[path = "../make.rs"]
mod make;

fn main() {
    let inputs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../inputs");
    let folders = [inputs.join("data"), inputs];
    for file in folders.iter().flat_map(fs::read_dir).flatten() {
        let path = file.unwrap().path();
        if path.extension().is_some_and(|e| e == "entries") {
            let shreds = make::shreds(&fs::read(&path).unwrap());
            fs::write(path.with_extension("shreds"), shreds).unwrap();
        }
    }
}
