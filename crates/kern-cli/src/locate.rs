//! `kern locate` — precision-first `path:line` code hints for a prompt.

use std::path::Path;

use kern_core::Result;

use crate::args::LocateArgs;
use crate::util;

pub fn cmd_locate(json: bool, dir: Option<&Path>, args: LocateArgs) -> Result<i32> {
    let project = util::discover_project(dir)?;
    let store = util::open_store(&project)?;
    let symbols = store.list_symbols()?;
    let query = args.query.join(" ");
    let hints = kern_context::locate_code(&symbols, &query, args.limit);
    if json {
        util::print_json(&hints)?;
    } else if hints.is_empty() {
        println!("No code hints found.");
    } else {
        for hint in &hints {
            println!(
                "{}:{}  {} ({})  score {:.3}",
                hint.path, hint.line, hint.name, hint.kind, hint.score
            );
        }
    }
    Ok(0)
}
