//! Reine `#![no_std]`-Pfadauflösung & Normalisierung (absolut, relativ, `.`, `..`, Mehrfach-`/`).

use alloc::string::String;
use alloc::vec::Vec;

/// Kanonisiert `input` ausgehend vom aktuellen Arbeitsverzeichnis `cwd`.
///
/// Beispiele:
/// - `resolve_canonical_path("/", "boot/efi/..")` -> `"/boot"`
/// - `resolve_canonical_path("/boot/efi", "../../..")` -> `"/"`
/// - `resolve_canonical_path("/boot/efi", "./EFI//BOOT/")` -> `"/boot/efi/EFI/BOOT"`
/// - `resolve_canonical_path("/mnt/data", "/boot/efi/FERRUM.TXT")` -> `"/boot/efi/FERRUM.TXT"`
pub fn resolve_canonical_path(cwd: &str, input: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    let trimmed = input.trim();
    if !trimmed.starts_with('/') {
        for seg in cwd.split('/') {
            if !seg.is_empty() && seg != "." {
                if seg == ".." {
                    let _ = parts.pop();
                } else {
                    parts.push(seg);
                }
            }
        }
    }
    for seg in trimmed.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            let _ = parts.pop();
        } else {
            parts.push(seg);
        }
    }
    if parts.is_empty() {
        return String::from("/");
    }
    let mut out = String::new();
    for seg in parts {
        out.push('/');
        out.push_str(seg);
    }
    out
}

/// Kürzt einen tiefen Prompt-Pfad für `1280×800`-Displays (`…/EFI/BOOT`).
pub fn compact_prompt_path(path: &str, max_chars: usize) -> String {
    if path.chars().count() <= max_chars {
        return String::from(path);
    }
    let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    if segs.is_empty() {
        return String::from("/");
    }
    let mut tail = String::new();
    for seg in segs.iter().rev() {
        let candidate_len = seg.chars().count() + 1 + tail.chars().count();
        if candidate_len + 1 > max_chars && !tail.is_empty() {
            break;
        }
        let mut next = String::with_capacity(candidate_len);
        next.push('/');
        next.push_str(seg);
        next.push_str(&tail);
        tail = next;
    }
    let mut res = String::with_capacity(tail.len() + 3);
    res.push('…');
    res.push_str(&tail);
    res
}

/// Prüft, ob `path` unterhalb von `mountpoint` liegt, und liefert den relativen Subpfad (`"/..."`).
pub fn strip_mount_prefix<'a>(path: &'a str, mountpoint: &str) -> Option<&'a str> {
    if mountpoint == "/" {
        return Some(path);
    }
    if path == mountpoint {
        return Some("/");
    }
    let rest = path.strip_prefix(mountpoint)?;
    if rest.starts_with('/') {
        Some(rest)
    } else {
        None
    }
}

/// Prüft, ob `dir` ein echter Vorfahr eines `mountpoint` ist (für synthetische `/`, `/boot`, `/mnt`).
#[cfg_attr(not(test), allow(dead_code))]
pub fn immediate_virtual_child<'a>(dir: &str, mountpoint: &'a str) -> Option<&'a str> {
    let rest = if dir == "/" {
        mountpoint.strip_prefix('/')?
    } else {
        let after = mountpoint.strip_prefix(dir)?;
        after.strip_prefix('/')?
    };
    let child = rest.split('/').next()?;
    if child.is_empty() {
        None
    } else {
        Some(child)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_absolute_relative_dot_dotdot_and_root_clamp() {
        assert_eq!(resolve_canonical_path("/", "boot/efi/.."), "/boot");
        assert_eq!(resolve_canonical_path("/boot/efi", "../../.."), "/");
        assert_eq!(
            resolve_canonical_path("/boot/efi", "./EFI//BOOT/"),
            "/boot/efi/EFI/BOOT"
        );
        assert_eq!(
            resolve_canonical_path("/mnt/data", "/boot/efi/FERRUM.TXT"),
            "/boot/efi/FERRUM.TXT"
        );
        assert_eq!(resolve_canonical_path("/", ""), "/");
    }

    #[test]
    fn mount_prefix_and_virtual_children_match_boundaries() {
        assert_eq!(strip_mount_prefix("/boot/efi", "/boot/efi"), Some("/"));
        assert_eq!(
            strip_mount_prefix("/boot/efi/EFI/BOOT", "/boot/efi"),
            Some("/EFI/BOOT")
        );
        assert_eq!(strip_mount_prefix("/boot/efi2", "/boot/efi"), None);
        assert_eq!(immediate_virtual_child("/", "/boot/efi"), Some("boot"));
        assert_eq!(immediate_virtual_child("/boot", "/boot/efi"), Some("efi"));
        assert_eq!(immediate_virtual_child("/boot/efi", "/boot/efi"), None);
    }
}
