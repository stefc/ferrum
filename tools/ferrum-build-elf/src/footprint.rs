//! Sektions- und Symbol-Footprint-Ranking (`elf_section_top`) für ELF64 & PE32/PE32+.

use std::collections::HashMap;
use std::path::Path;

use object::{
    Object, ObjectSection, ObjectSegment, ObjectSymbol, SegmentFlags, SymbolKind, SymbolSection,
};
use serde::Deserialize;

use crate::cache::{demangle_symbol, resolve_binary_alias, resolve_workspace, BinaryCache};

const DEFAULT_TOP_N: usize = 15;

/// Eingabeparameter für `elf_section_top`.
#[derive(Debug, Deserialize)]
pub struct SectionTopParams {
    #[serde(default)]
    pub binary: Option<String>,
    #[serde(default)]
    pub section: Option<String>,
    #[serde(default)]
    pub top_n: Option<usize>,
    #[serde(default)]
    pub symbol_filter: Option<String>,
    #[serde(default)]
    pub workspace_root: Option<String>,
}

/// Gecachte Sektions- und Symbolgrößen eines ELF/PE-Binary.
#[derive(Debug, Clone)]
pub struct FootprintData {
    pub format_label: String,
    pub file_size: u64,
    pub stripped_sections: bool,
    pub sections: Vec<SectionEntry>,
    pub symbols: Vec<SymbolFootprint>,
}

#[derive(Debug, Clone)]
pub struct SectionEntry {
    pub name: String,
    pub size: u64,
    pub vaddr: u64,
}

#[derive(Debug, Clone)]
pub struct SymbolFootprint {
    pub raw_name: String,
    pub demangled: String,
    pub section_name: String,
    pub size: u64,
    pub address: u64,
}

/// Führt `elf_section_top` aus und gibt Sektionsgrößen + Top-N-Symbole zurück.
pub fn run_section_top(
    default_workspace: &Path,
    cache: &BinaryCache,
    params: SectionTopParams,
) -> Result<(String, bool), String> {
    let ws = resolve_workspace(default_workspace, params.workspace_root.as_deref())?;
    let bin_spec = params
        .binary
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("a1278");
    let top_n = params.top_n.unwrap_or(DEFAULT_TOP_N);
    let sec_filter = params
        .section
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);
    let sym_filter = params
        .symbol_filter
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);

    let bin_path = resolve_binary_alias(&ws, bin_spec);
    if !bin_path.is_file() {
        return Err(format!(
            "Binary für '{bin_spec}' nicht gefunden: {}",
            bin_path.display()
        ));
    }

    let data = cache.get_or_parse_footprint(&bin_path, parse_footprint)?;
    let report = format_footprint_report(
        bin_spec,
        &bin_path,
        &data,
        sec_filter.as_deref(),
        top_n,
        sym_filter.as_deref(),
    );
    Ok((report, true))
}

/// Parst Sektionen (inkl. `.text`, `.rodata`/`.rdata`, `.data`, `.bss`) und Symbole.
pub fn parse_footprint(bytes: &[u8]) -> Result<FootprintData, String> {
    let file = object::File::parse(bytes)
        .map_err(|e| format!("Binary konnte nicht geparst werden: {e}"))?;

    let format_label = match (file.format(), file.is_64()) {
        (object::BinaryFormat::Elf, true) => "ELF64",
        (object::BinaryFormat::Elf, false) => "ELF32",
        (object::BinaryFormat::Pe, true) => "PE32+",
        (object::BinaryFormat::Pe, false) => "PE32",
        _ => "Unknown",
    }
    .to_string();

    let mut sections = Vec::new();
    let mut sec_names_by_idx = HashMap::new();
    for sec in file.sections() {
        let name = sec.name().unwrap_or("<unnamed>").to_string();
        sec_names_by_idx.insert(sec.index(), name.clone());
        if sec.size() > 0
            || matches!(
                name.as_str(),
                ".text" | ".rodata" | ".rdata" | ".data" | ".bss"
            )
        {
            sections.push(SectionEntry {
                name,
                size: sec.size(),
                vaddr: sec.address(),
            });
        }
    }

    let mut stripped_sections = false;
    if sections.is_empty() && file.format() == object::BinaryFormat::Elf {
        stripped_sections = true;
        for (idx, seg) in file.segments().enumerate() {
            let flags = match seg.flags() {
                SegmentFlags::Elf { p_flags } => format!(
                    "{}{}{}",
                    if (p_flags & object::elf::PF_R) != 0 {
                        "R"
                    } else {
                        "-"
                    },
                    if (p_flags & object::elf::PF_W) != 0 {
                        "W"
                    } else {
                        "-"
                    },
                    if (p_flags & object::elf::PF_X) != 0 {
                        "X"
                    } else {
                        "-"
                    },
                ),
                _ => "---".to_string(),
            };
            sections.push(SectionEntry {
                name: format!("PT_LOAD#{idx}({flags})"),
                size: seg.size(),
                vaddr: seg.address(),
            });
        }
    }

    let mut symbols = Vec::new();
    for sym in file.symbols() {
        if !sym.is_definition() || sym.kind() == SymbolKind::Section {
            continue;
        }
        let Ok(raw_name) = sym.name() else {
            continue;
        };
        if raw_name.is_empty() || raw_name.starts_with(".L") {
            continue;
        }
        let section_name = match sym.section() {
            SymbolSection::Section(idx) => sec_names_by_idx
                .get(&idx)
                .cloned()
                .unwrap_or_else(|| "<sec>".to_string()),
            SymbolSection::Common => ".bss".to_string(),
            SymbolSection::Absolute => "<abs>".to_string(),
            _ => "<other>".to_string(),
        };
        symbols.push(SymbolFootprint {
            raw_name: raw_name.to_string(),
            demangled: demangle_symbol(raw_name),
            section_name,
            size: sym.size(),
            address: sym.address(),
        });
    }

    symbols.sort_by(|a, b| {
        b.size
            .cmp(&a.size)
            .then_with(|| a.demangled.cmp(&b.demangled))
            .then_with(|| a.address.cmp(&b.address))
    });

    Ok(FootprintData {
        format_label,
        file_size: bytes.len() as u64,
        stripped_sections,
        sections,
        symbols,
    })
}

fn section_matches(sym_sec: &str, filter: &str) -> bool {
    let lower = sym_sec.to_ascii_lowercase();
    if lower == filter || lower.starts_with(&format!("{filter}.")) {
        return true;
    }
    // PE32/PE32+ nutzt `.rdata` als Äquivalent zu `.rodata`
    if filter == ".rodata" && lower == ".rdata" {
        return true;
    }
    false
}

fn format_footprint_report(
    bin_spec: &str,
    path: &Path,
    data: &FootprintData,
    sec_filter: Option<&str>,
    top_n: usize,
    sym_filter: Option<&str>,
) -> String {
    let mut out = Vec::new();
    let display_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(bin_spec);
    out.push(format!(
        "=== Footprint: {bin_spec} ({display_name}, {}, {} B) ===",
        data.format_label, data.file_size
    ));

    // Kern-Sektionen `.text`, `.rodata`/`.rdata`, `.data`, `.bss` aggregieren
    let mut text_b = 0u64;
    let mut rodata_b = 0u64;
    let mut data_b = 0u64;
    let mut bss_b = 0u64;
    let mut other_b = 0u64;

    for s in &data.sections {
        if s.name == ".text" || s.name.starts_with(".text.") {
            text_b += s.size;
        } else if s.name == ".rodata"
            || s.name.starts_with(".rodata.")
            || s.name == ".rdata"
            || s.name.starts_with(".rdata.")
        {
            rodata_b += s.size;
        } else if s.name == ".data" || s.name.starts_with(".data.") {
            data_b += s.size;
        } else if s.name == ".bss" || s.name.starts_with(".bss.") {
            bss_b += s.size;
        } else {
            other_b += s.size;
        }
    }

    if data.stripped_sections {
        out.push("  Hinweis: Gestripptes ELF ohne Section-Header (PT_LOAD-Segmente):".to_string());
        for s in &data.sections {
            out.push(format!(
                "    {:18} {:>10} B @ 0x{:x}",
                s.name, s.size, s.vaddr
            ));
        }
    } else {
        out.push(format!(
            "  Sektionen: .text={text_b} B | .rodata={rodata_b} B | .data={data_b} B | .bss={bss_b} B | sonstige={other_b} B"
        ));
    }

    let filtered: Vec<&SymbolFootprint> = data
        .symbols
        .iter()
        .filter(|sym| {
            if let Some(sf) = sec_filter {
                if !section_matches(&sym.section_name, sf) {
                    return false;
                }
            }
            if let Some(qf) = sym_filter {
                let hit = sym.demangled.to_ascii_lowercase().contains(qf)
                    || sym.raw_name.to_ascii_lowercase().contains(qf);
                if !hit {
                    return false;
                }
            }
            true
        })
        .collect();

    if data.symbols.is_empty() {
        out.push("  Symbole: Keine eingebettete .symtab/COFF-Symboltabelle vorhanden.".to_string());
    } else {
        let shown = top_n.min(filtered.len());
        out.push(format!(
            "  Top-{shown} Symbole (von {} passenden, {} gesamt):",
            filtered.len(),
            data.symbols.len()
        ));
        for sym in filtered.iter().take(top_n) {
            out.push(format!(
                "    {:8} B  [{:<7}]  {}",
                sym.size, sym.section_name, sym.demangled
            ));
        }
    }

    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_fixtures::{
        build_elf64_x86_64, build_pe_image, SynthFunc, SynthSym, STT_FUNC, STT_OBJECT,
    };

    #[test]
    fn ranks_demangled_symbols_and_filters_by_section() {
        let extra = [
            SynthSym {
                name: "_ZN13ferrum_kernel9BIG_ARRAY17h0000000000000001E",
                section_index: 4,
                value: 0xFFFF_FFFF_8403_0000,
                size: 4096,
                st_type: STT_OBJECT,
                global: true,
            },
            SynthSym {
                name: "_ZN13ferrum_kernel11SMALL_CONST17h0000000000000002E",
                section_index: 2,
                value: 0xFFFF_FFFF_8401_0000,
                size: 256,
                st_type: STT_OBJECT,
                global: true,
            },
        ];
        let elf = build_elf64_x86_64(
            &[SynthFunc {
                name: "kernel_main",
                code: &[0x90, 0xc3],
                st_type: STT_FUNC,
                explicit_size: None,
            }],
            &extra,
            &[1u8; 256],
            &[2u8; 32],
            4096,
            None,
        );
        let fp = parse_footprint(&elf).unwrap();
        assert_eq!(fp.format_label, "ELF64");
        assert_eq!(fp.symbols[0].demangled, "ferrum_kernel::BIG_ARRAY");
        assert_eq!(fp.symbols[0].size, 4096);
        assert_eq!(fp.symbols[0].section_name, ".bss");

        let report = format_footprint_report(
            "a1278",
            Path::new("ferrum-kernel"),
            &fp,
            Some(".rodata"),
            5,
            Some("small"),
        );
        assert!(report.contains("ferrum_kernel::SMALL_CONST"));
        assert!(!report.contains("BIG_ARRAY"));
    }

    #[test]
    fn parses_pe32_plus_sections_cleanly() {
        let pe = build_pe_image(true, &[0x90, 0x90, 0xc3]);
        let fp = parse_footprint(&pe).unwrap();
        assert_eq!(fp.format_label, "PE32+");
        assert!(fp.sections.iter().any(|s| s.name == ".text" && s.size >= 3));
    }
}
