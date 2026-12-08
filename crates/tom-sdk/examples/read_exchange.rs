use std::{error::Error, fs::File};
use tom_sdk::{computation::Package, exchange::Document};

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let [text_file, id, computation_file] = args.as_slice() else {
        return Err("usage: read_exchange DOCUMENT.tom TEXT_ID COMPUTATION.tomc".into());
    };
    let text_id = id.to_str().ok_or("expected a UTF-8 text record ID")?;
    let document = Document::open(File::open(text_file)?)?;
    let computation = Package::read(File::open(computation_file)?)?;
    println!("{}", document.text(text_id)?);
    println!("{} computation definitions", computation.definitions.len());
    Ok(())
}
