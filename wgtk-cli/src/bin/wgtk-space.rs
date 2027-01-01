//! Compiled spaces (`space.bin`), the maps as the game loads them: listing what their sections hold.

use std::collections::HashMap;
use std::process::ExitCode;
use std::path::PathBuf;
use std::io::Cursor;

use clap::{Args, Parser, Subcommand};

use wgtk::space::bin::{SpaceBin, SpaceSection, Bsmi, Bsmo, Bwal, Bwcs, Bwsg, Bwst, Bwt2};
use wgtk::program::{self, ProgramResult};

use wgtk_cli::{read_input, HumanArgs};


/// Compiled space (space.bin) inspection, to study its sections.
///
/// A compiled space is a table of sections, each identified by 4 characters, most of
/// them runs of vectors: a vector being its element size, its element count, then its
/// elements. Strings are referenced by their hash in the BWST section.
#[derive(Debug, Parser)]
#[command(version, author, disable_help_subcommand = true, max_term_width = 100)]
pub struct Cli {
    #[command(flatten)]
    pub human: HumanArgs,
    /// If specified, the compiled space is read from a file instead of stdin (fd 0),
    /// pipe 'wgtk-res <dir> read spaces/<name>/space.bin' into it say.
    #[arg(short, long)]
    pub file: Option<PathBuf>,
    #[command(subcommand)]
    pub cmd: SpaceCommand,
}

#[derive(Debug, Subcommand)]
pub enum SpaceCommand {
    /// List its sections: their identifier, offset and length.
    Sections,
    /// List its string table (BWST), each string with its hash.
    Strings,
    /// Walk a section as a run of vectors, the elements of each as 32-bit words, both as
    /// integers and floats, the integers that are string hashes resolved.
    Vectors(SpaceVectorsArgs),
    /// List its static models (BSMO) with their collision, render primitives, bounds and
    /// how many times BSMI places each.
    Models,
}

#[derive(Debug, Args)]
pub struct SpaceVectorsArgs {
    /// The section's identifier, 'BSMO' say.
    pub section: String,
    /// How many elements of each vector to show.
    #[arg(short, long, default_value_t = 3)]
    pub rows: usize,
}


fn main() -> ExitCode {
    program::exit(run(Cli::parse()))
}

/// Machine readable, each command prints one record per line, its fields separated by
/// tabs, a record kind first when there are several; human readable, aligned and with
/// units.
fn run(args: Cli) -> ProgramResult<()> {

    let human = args.human.is_human();
    let content = read_input(args.file.as_deref())?;
    let mut space = SpaceBin::from_reader(Cursor::new(&content[..]))
        .map_err(|e| format!("Failed to read compiled space: {e}"))?;

    match args.cmd {
        SpaceCommand::Sections => {
            // What the sections decoded are, as `wgtk::space::bin` names them.
            let known = [
                (Bwst::ID, "BWST, string table"),
                (Bwal::ID, "BWAL, asset list"),
                (Bwcs::ID, "BWCS, compiled space settings"),
                (Bwsg::ID, "BWSG, static geometry"),
                (*b"BSGD", "static geometry data, BWSG's"),
                (Bwt2::ID, "BWT2, terrain"),
                (Bsmo::ID, "BSMO, static models"),
                (Bsmi::ID, "BSMI, static model instances"),
            ];
            if human {
                println!("id        offset       size  decoded as");
            }
            for header in space.sections() {
                let id = id_str(&header.id);
                if human {
                    let decoded = known.iter().find(|(id, _)| *id == header.id).map_or("-", |(_, name)| name);
                    println!("{id}  {:>10}  {:>9}  {decoded}", header.offset, kilobytes(header.len));
                } else {
                    println!("{id}\t{}\t{}", header.offset, header.len);
                }
            }
        }
        SpaceCommand::Strings => {
            let strings = strings(&mut space)?;
            let mut strings: Vec<_> = strings.strings.iter().collect();
            strings.sort_by(|a, b| a.1.cmp(b.1));
            let separator = if human { " " } else { "\t" };
            for (hash, string) in strings {
                println!("{hash:08x}{separator}{string}");
            }
        }
        SpaceCommand::Vectors(args) => cmd_vectors(human, &mut space, &content, args)?,
        SpaceCommand::Models => cmd_models(human, &mut space)?,
    }

    Ok(())

}

/// Machine readable, a `vector` record for each vector (its index, offset, count and
/// element size), then an `element` record for each element shown (its vector's index,
/// its own, then its words as hexadecimal, or its bytes), and a `rest` record for what
/// follows the vectors (its offset and size). Human readable, the words as what they
/// most likely are. The section's bytes are taken from the compiled space's, `content`.
fn cmd_vectors(human: bool, space: &mut Bin, content: &[u8], args: SpaceVectorsArgs) -> ProgramResult<()> {

    let strings = strings(space).ok();
    let id: [u8; 4] = args.section.as_bytes().try_into()
        .map_err(|_| format!("A section identifier has 4 characters, not '{}'", args.section))?;
    let header = space.section(id)
        .ok_or_else(|| format!("No section {}", args.section))?;
    let bytes = content.get(header.offset..header.offset + header.len)
        .ok_or_else(|| format!("Section {} is past the end of the compiled space", args.section))?;

    // Vectors follow one another as long as their heads make sense.
    let mut pos = 0;
    let mut index = 0;
    while pos + 8 <= bytes.len() {
        let size = u32::from_le_bytes(bytes[pos..pos + 4].try_into().unwrap()) as usize;
        let count = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().unwrap()) as usize;
        if size == 0 || pos + 8 + size * count > bytes.len() {
            break;
        }
        if human {
            let words = match size / 4 {
                _ if size % 4 != 0 => String::new(),
                1 => ", 1 word".to_string(),
                words => format!(", {words} words"),
            };
            println!("#{index} at {pos}: {count} elements of {size} bytes{words}");
        } else {
            println!("vector\t{index}\t{pos}\t{count}\t{size}");
        }
        for row in 0..count.min(args.rows) {
            let element = &bytes[pos + 8 + row * size..pos + 8 + (row + 1) * size];
            if human {
                let words: Vec<String> = if size % 4 == 0 {
                    element.chunks_exact(4).map(|w| describe_word(word(w), strings.as_ref())).collect()
                } else {
                    element.iter().map(|byte| format!("{byte:02x}")).collect()
                };
                println!("  [{row}] {}", words.join("  "));
            } else {
                let words: Vec<String> = if size % 4 == 0 {
                    element.chunks_exact(4).map(|w| format!("{:08x}", word(w))).collect()
                } else {
                    vec![element.iter().map(|byte| format!("{byte:02x}")).collect()]
                };
                println!("element\t{index}\t{row}\t{}", words.join("\t"));
            }
        }
        pos += 8 + size * count;
        index += 1;
    }

    if pos < bytes.len() {
        if human {
            println!("{} bytes left that aren't a vector, from {pos}", bytes.len() - pos);
        } else {
            println!("rest\t{pos}\t{}", bytes.len() - pos);
        }
    }

    Ok(())

}

/// Machine readable, a model per line: its index, how many times it is placed, its
/// primitives, its collision and its material, `-` for none, then its bounds' minimum and
/// maximum coordinates.
fn cmd_models(human: bool, space: &mut Bin) -> ProgramResult<()> {

    let strings = strings(space)?;
    let models: Bsmo = space.read_section().map_err(|e| format!("Failed to read the static models: {e}"))?;
    let instances: Bsmi = space.read_section().map_err(|e| format!("Failed to read the static model instances: {e}"))?;

    let mut placed = HashMap::<u32, usize>::new();
    for instance in &instances.instances {
        *placed.entry(instance.model).or_default() += 1;
    }


    if !human {
        for (index, model) in models.models.iter().enumerate() {
            let [min, max] = model.bounds.map(|v| v.to_array());
            let (havok, material) = match model.havok_fnv {
                Some(havok) => (name(&strings, havok), name(&strings, model.material_fnv)),
                None => ("-".to_string(), "-".to_string()),
            };
            println!("{index}\t{}\t{}\t{havok}\t{material}\t{}\t{}\t{}\t{}\t{}\t{}",
                placed.get(&(index as u32)).copied().unwrap_or(0), name(&strings, model.primitives_fnv),
                min[0], min[1], min[2], max[0], max[1], max[2]);
        }
        return Ok(());
    }

    let colliding = models.models.iter().filter(|model| model.havok_fnv.is_some()).count();
    println!("{} models, {} with collision, placed {} times", models.models.len(), colliding, instances.instances.len());

    for (index, model) in models.models.iter().enumerate() {
        let [min, max] = model.bounds;
        println!();
        println!("#{index} placed {}×: {}", placed.get(&(index as u32)).copied().unwrap_or(0), name(&strings, model.primitives_fnv));
        match model.havok_fnv {
            Some(havok) => println!("    collision {}, material {}", name(&strings, havok), name(&strings, model.material_fnv)),
            None => println!("    no collision"),
        }
        println!("    bounds {} to {}", point(min.to_array()), point(max.to_array()));
    }

    Ok(())

}

/// A compiled space read whole from the input.
type Bin<'a> = SpaceBin<Cursor<&'a [u8]>>;

fn strings(space: &mut Bin) -> ProgramResult<Bwst> {
    space.read_section().map_err(|e| format!("Failed to read the string table: {e}"))
}

/// A 32-bit word as what it most likely is: the string it is the hash of, -1, a small
/// integer, a float, else its hexadecimal.
fn describe_word(word: u32, strings: Option<&Bwst>) -> String {
    if let Some(string) = strings.and_then(|strings| strings.get_string(word)) {
        return format!("\"{string}\"");
    }
    let float = f32::from_bits(word);
    if word == u32::MAX {
        "-1".to_string()
    } else if word < 1_000_000 {
        word.to_string()
    } else if float.is_finite() && (1e-4..1e7).contains(&float.abs()) {
        let float = format!("{float:.4}");
        float.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        format!("{word:#010x}")
    }
}

/// A little-endian word.
fn word(bytes: &[u8]) -> u32 {
    u32::from_le_bytes(bytes.try_into().unwrap())
}

/// The string of a hash, `?` if it has none.
fn name(strings: &Bwst, hash: u32) -> String {
    strings.get_string(hash).unwrap_or("?").to_string()
}

/// A point with 2 decimals.
fn point([x, y, z]: [f32; 3]) -> String {
    format!("({x:.2}, {y:.2}, {z:.2})")
}

/// A size in bytes, kilobytes or megabytes.
fn kilobytes(size: usize) -> String {
    match size {
        0..1024 => format!("{size} B"),
        1024..1048576 => format!("{:.1} kB", size as f32 / 1024.0),
        _ => format!("{:.1} MB", size as f32 / 1048576.0),
    }
}

fn id_str(id: &[u8; 4]) -> String {
    id.iter().map(|&c| c as char).collect()
}
