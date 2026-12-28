//! Takes in every file of `languages`, so that one more language is one more file.

#[path = "src/words/plural.rs"]
mod plural;
#[path = "src/words/po.rs"]
mod po;

use std::path::{Path, PathBuf};
use std::{env, fs};

fn main() {
    let folder = Path::new(&env::var("CARGO_MANIFEST_DIR").unwrap()).join("languages");
    println!("cargo::rerun-if-changed={}", folder.display());
    let files = fs::read_dir(&folder).expect("the folder of the languages is there");
    let mut paths: Vec<PathBuf> = files.map(|file| file.unwrap().path()).collect();
    paths.retain(|path| path.extension().is_some_and(|it| it == "po"));
    paths.sort();
    let languages: String = paths.iter().map(|path| language(path)).collect();
    let out = Path::new(&env::var("OUT_DIR").unwrap()).join("languages.rs");
    fs::write(out, format!("&[{languages}]")).unwrap();
}

/// A `Language` of `src/words/mod.rs`. A mistake in the file ends the build.
fn language(path: &Path) -> String {
    let code = path.file_stem().unwrap().to_str().unwrap();
    let file = match po::read(&fs::read_to_string(path).unwrap()) {
        Ok(file) => file,
        Err(problem) => {
            println!("cargo::error=languages/{code}.po:{problem}.");
            return String::new();
        }
    };
    let entries = file.entries.iter().map(|entry| {
        let po::Entry {
            context,
            english,
            many,
            forms,
        } = entry;
        format!(
            "Entry {{ context: {context:?}, english: {english:?}, many: {many:?}, \
             forms: &{forms:?} }},"
        )
    });
    let entries: String = entries.collect();
    let po::File {
        name,
        system,
        fonts,
        plural,
        stop,
        ..
    } = file;
    format!(
        "Language {{ code: {code:?}, name: {name:?}, system: &{system:?}, fonts: &{fonts:?}, \
         plural: {plural:?}, stop: {stop:?}, entries: &[{entries}] }},"
    )
}
