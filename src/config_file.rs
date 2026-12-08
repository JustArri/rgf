use crate::{
    config::{self, CONFIG_FILE},
    error::{Error, Result},
};
use std::{fs, path::Path};
use toml_edit::{ArrayOfTables, DocumentMut, Item, Table, value};

/// Comments and formatting of an existing file are kept.
pub fn read(path: &Path) -> Result<DocumentMut> {
    let content = match fs::read_to_string(path) {
        Ok(content) => content,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(Error::io(path, e)),
    };

    match content.parse::<DocumentMut>() {
        Ok(doc) => Ok(doc),
        Err(e) => Err(Error::Usage(format!("{}: {e}", path.display()))),
    }
}

/// The document is checked against the config format before it is written.
pub fn write(path: &Path, doc: &DocumentMut) -> Result<()> {
    let content = doc.to_string();

    config::check(&content).map_err(|e| Error::Usage(format!("{}: {e}", path.display())))?;

    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| Error::io(dir, e))?;
    }

    fs::write(path, content).map_err(|e| Error::io(path, e))
}

pub fn instances_mut(doc: &mut DocumentMut) -> Result<&mut ArrayOfTables> {
    let item = doc.entry("instances").or_insert(Item::ArrayOfTables(ArrayOfTables::new()));

    match item.as_array_of_tables_mut() {
        Some(tables) => Ok(tables),
        None => Err(Error::Usage("'instances' must be written as [[instances]]".to_owned())),
    }
}

pub fn instance_table(uri: &str, provider: &str) -> Table {
    let mut table = Table::new();

    table["url"] = value(uri);
    table["provider"] = value(provider);

    table
}

/// Adds an `[[instances]]` entry to the user's config file and returns the file.
pub fn remember_instance(uri: &str, provider: &str) -> Result<std::path::PathBuf> {
    let path = config::config_dirs()[0].join(CONFIG_FILE);
    let mut doc = read(&path)?;

    instances_mut(&mut doc)?.push(instance_table(uri, provider));
    write(&path, &doc)?;

    Ok(path)
}
