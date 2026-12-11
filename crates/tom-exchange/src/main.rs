use std::{
    env,
    fs::{self, File, OpenOptions},
    io::{self, BufReader, Write},
    path::Path,
};
use tom_exchange::{Document, Header, Row};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let arguments: Vec<String> = env::args().skip(1).collect();
    match arguments.as_slice() {
        [op] if op == "--version" => {
            println!("{}", serde_json::json!({"version": env!("CARGO_PKG_VERSION")}));
        }
        [op, input] if op == "validate" => {
            let doc = Document::open(File::open(input)?)?;
            println!("{}", serde_json::json!({"sha256":doc.digest,"rows":doc.len(),"bytes":doc.byte_len()}));
        }
        [op, input, text] if op == "text" => {
            io::stdout().lock().write_all(Document::open(File::open(input)?)?.text(text)?.as_bytes())?;
        }
        [op, input, output] if op == "roundtrip" => {
            let doc = Document::open(File::open(input)?)?;
            publish(output, |file| doc.write_to(file))?;
        }
        [op, input, output, ids @ ..] if op == "select" && !ids.is_empty() => {
            let doc = Document::open(File::open(input)?)?.select(ids)?;
            publish(output, |file| doc.write_to(file))?;
        }
        [op, input, output] if op == "write" => {
            let mut source = BufReader::new(File::open(input)?);
            let header: Header = serde_json::from_value(tom_exchange::read_json_line(&mut source)?.ok_or("header missing")?)?;
            publish(output, |file| {
            let mut input_error = Ok(());
            let rows = std::iter::from_fn(|| {
                match tom_exchange::read_json_line(&mut source).and_then(|line| {
                    line.map(serde_json::from_value::<Row>).transpose().map_err(Into::into)
                }) {
                    Ok(row) => row,
                    Err(error) => { input_error = Err(error); None }
                }
            });
                let result = tom_exchange::write(&header, rows, file);
                input_error?;
                result
            })?;
        }
        _ => return Err("usage: tom-exchange --version | validate FILE | text FILE ID | roundtrip FILE OUTPUT | select FILE OUTPUT ID... | write HEADER-AND-BODY OUTPUT".into()),
    }
    Ok(())
}

fn publish(
    path: impl AsRef<Path>,
    write: impl FnOnce(&mut File) -> tom_exchange::Result<()>,
) -> Result<(), Box<dyn std::error::Error>> {
    let path = path.as_ref();
    let mut key = [0; 16];
    getrandom::fill(&mut key).map_err(|_| "temporary identity unavailable")?;
    let temporary = path.with_file_name(format!(".tom-text-{:032x}", u128::from_be_bytes(key)));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temporary)?;
    let result = (|| {
        write(&mut file)?;
        file.sync_all()?;
        fs::hard_link(&temporary, path)?;
        Ok::<_, tom_exchange::Error>(())
    })();
    fs::remove_file(temporary)?;
    Ok(result?)
}
