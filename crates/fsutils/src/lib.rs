//! Host-testbare reine Parser-, Sortier- und Pfad-Helfer für `fsutils.elf`.

#![cfg_attr(not(test), no_std)]

use core::cmp::Ordering;

/// Maximale Anzahl gleichzeitig übergebener Pfad-Argumente in einem CLI-Aufruf.
pub const MAX_CLI_PATHS: usize = 32;

/// Maximale Rekursionstiefe für `rm -r` / `cp -r` (Zyklus- und Stack-Schutz).
pub const MAX_RECURSION_DEPTH: usize = 16;

/// Geparste Optionen für `ls`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LsOpts {
    pub long: bool,
    pub show_all: bool,
    pub human: bool,
    pub one_per_line: bool,
    pub reverse: bool,
    pub sort_size: bool,
}

/// Parst `ls`-Flags (`-l`, `-a`, `-h`, `-1`, `-r`, `-S` inkl. Kombinationen wie `-la`, `-lhSr`)
/// und sammelt bis zu [`MAX_CLI_PATHS`] Pfad-Argumente.
pub fn parse_ls_args<'a>(raw: &'a str, paths: &mut [&'a str; MAX_CLI_PATHS]) -> (LsOpts, usize) {
    let mut opts = LsOpts::default();
    let mut count = 0usize;
    let mut end_opts = false;
    for tok in raw.split_whitespace() {
        if !end_opts && tok == "--" {
            end_opts = true;
            continue;
        }
        if !end_opts && tok.starts_with('-') && tok.len() > 1 {
            let mut valid = true;
            for b in tok.as_bytes()[1..].iter() {
                match b {
                    b'l' | b'a' | b'h' | b'1' | b'r' | b'S' => {}
                    _ => {
                        valid = false;
                        break;
                    }
                }
            }
            if valid {
                for b in tok.as_bytes()[1..].iter() {
                    match b {
                        b'l' => opts.long = true,
                        b'a' => opts.show_all = true,
                        b'h' => opts.human = true,
                        b'1' => opts.one_per_line = true,
                        b'r' => opts.reverse = true,
                        b'S' => opts.sort_size = true,
                        _ => {}
                    }
                }
                continue;
            }
        }
        if count < MAX_CLI_PATHS {
            paths[count] = tok;
            count += 1;
        }
    }
    (opts, count)
}

/// Vergleicht zwei `ls`-Einträge gemäß `-S` (absteigend nach Größe) und `-r` (umgekehrt).
/// Standard: Verzeichnisse zuerst, danach alphabetisch.
pub fn compare_ls_entries(
    a_is_dir: bool,
    a_name: &str,
    a_size: u64,
    b_is_dir: bool,
    b_name: &str,
    b_size: u64,
    opts: LsOpts,
) -> Ordering {
    let base = if opts.sort_size {
        b_size.cmp(&a_size).then_with(|| a_name.cmp(b_name))
    } else {
        (!a_is_dir)
            .cmp(&(!b_is_dir))
            .then_with(|| a_name.cmp(b_name))
    };
    if opts.reverse {
        base.reverse()
    } else {
        base
    }
}

/// Geparste Optionen für `cat`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CatOpts {
    pub hex_mode: bool,
    pub number_all: bool,
    pub number_nonblank: bool,
    pub squeeze_blank: bool,
    pub head_limit: Option<usize>,
}

/// Parst `cat`-Flags (`-n`, `-b`, `-s`, `--head N`, `--hex`, kombinierte Flags) und Multi-Pfade.
pub fn parse_cat_args<'a>(raw: &'a str, paths: &mut [&'a str; MAX_CLI_PATHS]) -> (CatOpts, usize) {
    let mut opts = CatOpts::default();
    let mut count = 0usize;
    let mut end_opts = false;
    let mut it = raw.split_whitespace();
    while let Some(tok) = it.next() {
        if !end_opts && tok == "--" {
            end_opts = true;
            continue;
        }
        if !end_opts && tok == "--hex" {
            opts.hex_mode = true;
            continue;
        }
        if !end_opts && tok == "--head" {
            if let Some(n_str) = it.next() {
                if let Ok(n) = n_str.parse::<usize>() {
                    opts.head_limit = Some(n.max(1));
                }
            } else {
                opts.head_limit = Some(256);
            }
            continue;
        }
        if !end_opts && tok.starts_with('-') && tok.len() > 1 {
            let mut valid = true;
            for b in tok.as_bytes()[1..].iter() {
                if !matches!(b, b'n' | b'b' | b's') {
                    valid = false;
                    break;
                }
            }
            if valid {
                for b in tok.as_bytes()[1..].iter() {
                    match b {
                        b'n' => opts.number_all = true,
                        b'b' => opts.number_nonblank = true,
                        b's' => opts.squeeze_blank = true,
                        _ => {}
                    }
                }
                continue;
            }
        }
        if count < MAX_CLI_PATHS {
            paths[count] = tok;
            count += 1;
        }
    }
    // POSIX/uutils: `-b` überschreibt `-n`.
    if opts.number_nonblank {
        opts.number_all = false;
    }
    (opts, count)
}

/// Geparste Optionen für `mkdir` / `rmdir`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DirOpOpts {
    pub parents: bool,
    pub verbose: bool,
}

pub fn parse_dir_op_args<'a>(
    raw: &'a str,
    paths: &mut [&'a str; MAX_CLI_PATHS],
) -> (DirOpOpts, usize) {
    let mut opts = DirOpOpts::default();
    let mut count = 0usize;
    let mut end_opts = false;
    for tok in raw.split_whitespace() {
        if !end_opts && tok == "--" {
            end_opts = true;
            continue;
        }
        if !end_opts && tok.starts_with('-') && tok.len() > 1 {
            let mut valid = true;
            for b in tok.as_bytes()[1..].iter() {
                if !matches!(b, b'p' | b'v') {
                    valid = false;
                    break;
                }
            }
            if valid {
                for b in tok.as_bytes()[1..].iter() {
                    match b {
                        b'p' => opts.parents = true,
                        b'v' => opts.verbose = true,
                        _ => {}
                    }
                }
                continue;
            }
        }
        if count < MAX_CLI_PATHS {
            paths[count] = tok;
            count += 1;
        }
    }
    (opts, count)
}

/// Geparste Optionen für `rm`, `cp`, `mv`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MutOpOpts {
    pub recursive: bool,
    pub force: bool,
    pub verbose: bool,
}

pub fn parse_mut_op_args<'a>(
    raw: &'a str,
    paths: &mut [&'a str; MAX_CLI_PATHS],
) -> (MutOpOpts, usize) {
    let mut opts = MutOpOpts::default();
    let mut count = 0usize;
    let mut end_opts = false;
    for tok in raw.split_whitespace() {
        if !end_opts && tok == "--" {
            end_opts = true;
            continue;
        }
        if !end_opts && tok.starts_with('-') && tok.len() > 1 {
            let mut valid = true;
            for b in tok.as_bytes()[1..].iter() {
                if !matches!(b, b'r' | b'R' | b'f' | b'v') {
                    valid = false;
                    break;
                }
            }
            if valid {
                for b in tok.as_bytes()[1..].iter() {
                    match b {
                        b'r' | b'R' => opts.recursive = true,
                        b'f' => opts.force = true,
                        b'v' => opts.verbose = true,
                        _ => {}
                    }
                }
                continue;
            }
        }
        if count < MAX_CLI_PATHS {
            paths[count] = tok;
            count += 1;
        }
    }
    (opts, count)
}

/// Ruft `f` der Reihe nach für jedes Präfix von `path` auf (z. B. `"/a/b/c"` → `"/a"`, `"/a/b"`, `"/a/b/c"`).
pub fn for_each_mkdir_prefix<'a, F: FnMut(&'a str) -> bool>(path: &'a str, mut f: F) {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return;
    }
    let bytes = trimmed.as_bytes();
    let mut i = usize::from(bytes[0] == b'/');
    while i < bytes.len() {
        if bytes[i] == b'/' {
            let prefix = &trimmed[..i];
            if !prefix.is_empty() && !f(prefix) {
                return;
            }
            while i < bytes.len() && bytes[i] == b'/' {
                i += 1;
            }
        } else {
            i += 1;
        }
    }
    let _ = f(trimmed);
}

/// Gibt den Elternpfad ohne abschließenden Slash zurück (oder `None` für Root/einstufige Pfade).
pub fn parent_path(path: &str) -> Option<&str> {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    let slash = trimmed.rfind('/')?;
    if slash == 0 {
        return None;
    }
    let p = &trimmed[..slash];
    if p.is_empty() {
        None
    } else {
        Some(p)
    }
}

/// Gibt den Dateinamen (letzte Komponente) eines Pfads zurück.
pub fn basename(path: &str) -> &str {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return "/";
    }
    match trimmed.rfind('/') {
        Some(idx) => &trimmed[idx + 1..],
        None => trimmed,
    }
}

/// Fügt `dir` und `leaf` in `buf` zu einem sauberen Pfad zusammen.
pub fn join_path_buf<'a>(dir: &str, leaf: &str, buf: &'a mut [u8]) -> Option<&'a str> {
    let d = dir.trim_end_matches('/');
    let l = leaf.trim_start_matches('/');
    let need = if d.is_empty() {
        1 + l.len()
    } else {
        d.len() + 1 + l.len()
    };
    if need > buf.len() {
        return None;
    }
    let mut pos = 0usize;
    if !d.is_empty() {
        buf[..d.len()].copy_from_slice(d.as_bytes());
        pos = d.len();
    }
    buf[pos] = b'/';
    pos += 1;
    buf[pos..pos + l.len()].copy_from_slice(l.as_bytes());
    pos += l.len();
    core::str::from_utf8(&buf[..pos]).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ls_parser_and_comparators_handle_size_and_reverse() {
        let mut paths = [""; MAX_CLI_PATHS];
        let (opts, n) = parse_ls_args("-lhSr /boot /mnt/data", &mut paths);
        assert!(opts.long && opts.human && opts.sort_size && opts.reverse);
        assert!(!opts.show_all && !opts.one_per_line);
        assert_eq!(n, 2);
        assert_eq!(paths[0], "/boot");
        assert_eq!(paths[1], "/mnt/data");

        // Standard: Verzeichnis vor Datei
        assert_eq!(
            compare_ls_entries(true, "z", 0, false, "a", 100, LsOpts::default()),
            Ordering::Less
        );
        // -S: Größere Datei zuerst
        let sz = LsOpts {
            sort_size: true,
            ..LsOpts::default()
        };
        assert_eq!(
            compare_ls_entries(false, "big", 4096, false, "small", 16, sz),
            Ordering::Less
        );
        // -S -r: Kleinere Datei zuerst
        let sz_rev = LsOpts {
            sort_size: true,
            reverse: true,
            ..LsOpts::default()
        };
        assert_eq!(
            compare_ls_entries(false, "big", 4096, false, "small", 16, sz_rev),
            Ordering::Greater
        );
    }

    #[test]
    fn cat_parser_handles_n_b_s_and_multi_files() {
        let mut paths = [""; MAX_CLI_PATHS];
        let (opts, n) = parse_cat_args("-ns -b --head 40 f1.txt f2.txt", &mut paths);
        assert!(opts.number_nonblank);
        assert!(!opts.number_all);
        assert!(opts.squeeze_blank);
        assert_eq!(opts.head_limit, Some(40));
        assert_eq!(n, 2);
        assert_eq!(&paths[..2], &["f1.txt", "f2.txt"]);
    }

    #[test]
    fn mkdir_prefix_and_parent_path_work_on_nested_paths() {
        let mut got = [""; 4];
        let mut k = 0usize;
        for_each_mkdir_prefix("/a/b/c/", |p| {
            got[k] = p;
            k += 1;
            true
        });
        assert_eq!(k, 3);
        assert_eq!(&got[..3], &["/a", "/a/b", "/a/b/c"]);

        assert_eq!(parent_path("/a/b/c"), Some("/a/b"));
        assert_eq!(parent_path("/a/b"), Some("/a"));
        assert_eq!(parent_path("/a"), None);
    }

    #[test]
    fn join_path_and_basename_resolve_target_dirs() {
        let mut buf = [0u8; 64];
        assert_eq!(basename("/mnt/data/test.txt"), "test.txt");
        assert_eq!(
            join_path_buf("/mnt/data/sub/", "test.txt", &mut buf),
            Some("/mnt/data/sub/test.txt")
        );
        assert_eq!(join_path_buf("/", "root", &mut buf), Some("/root"));
    }
}
