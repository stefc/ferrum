//! Dateisystem-Shell-Befehle (Milestone 9, `Option A`: `FAT32 ro` + `exFAT rw`).
//!
//! Kernbefehle: `pwd`, `cd`, `ls`, `cat`
//! Verwaltung & exFAT-Schreibtests: `mount`, `umount`, `df`, `stat`, `mkdir`, `write`, `touch`, `rm`, `rmdir`

#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
mod active {
    use alloc::string::String;
    use alloc::vec;
    use alloc::vec::Vec;
    use core::fmt::Write;

    use ferrum_common::HalPlatform;
    use ferrum_hal::fs::{FsDirEntry, FsNodeKind};

    use crate::drivers::storage::{resolve_target, BlockSubsystem};
    use crate::drivers::usb::UsbSubsystem;
    use crate::fs::{MountMode, VfsState};
    use crate::tty::TtySessionServer;

    const CAT_STREAM_CHUNK: usize = 4 * 1024;
    const CAT_DEFAULT_MAX_LINES: usize = 256;
    const COPY_MAX_BYTES: usize = 8 * 1024 * 1024;

    struct CatOptions {
        file_size: u64,
        hex_mode: bool,
        number_lines: bool,
        head_limit: Option<usize>,
    }

    struct FsCmdIo<'a> {
        vfs: &'a mut VfsState,
        storage: &'a mut BlockSubsystem,
        usb: &'a mut UsbSubsystem,
        plat: &'a mut dyn HalPlatform,
    }

    /// Streamt eine Datei in `4-KiB`-Chunks aus dem VFS (ohne hartes `16-KiB`-Abbruch-Limit!).
    #[inline(never)]
    fn stream_cat_file(target: &str, opts: CatOptions, io: &mut FsCmdIo<'_>, out: &mut String) {
        if opts.hex_mode {
            let want = opts.file_size.min(512) as usize;
            let mut buf = vec![0u8; want];
            match io
                .vfs
                .read_file_range(target, 0, &mut buf, io.storage, io.usb, io.plat)
            {
                Ok(got) => {
                    let mut ssz = String::new();
                    fmt_bytes_short(opts.file_size, &mut ssz);
                    let _ = writeln!(out, "[FS] HEX {} ({}):", target, ssz);
                    format_hex_dump(&buf[..got], out);
                }
                Err(e) => {
                    let _ = writeln!(out, "[FS] cat {}: {}", target, e.as_str());
                }
            }
            return;
        }
        let mut chunk = vec![0u8; CAT_STREAM_CHUNK];
        let mut offset = 0u64;
        let mut line_no = 0usize;
        let mut pending = String::new();
        let mut checked_bin = false;
        let mut truncated_lines = false;
        while offset < opts.file_size {
            let to_read = (opts.file_size - offset).min(CAT_STREAM_CHUNK as u64) as usize;
            let got = match io.vfs.read_file_range(
                target,
                offset,
                &mut chunk[..to_read],
                io.storage,
                io.usb,
                io.plat,
            ) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) => {
                    let _ = writeln!(out, "[FS] cat {}: {}", target, e.as_str());
                    return;
                }
            };
            if !checked_bin {
                checked_bin = true;
                if is_binary_preview(&chunk[..got]) {
                    let mut ssz = String::new();
                    fmt_bytes_short(opts.file_size, &mut ssz);
                    let _ = writeln!(
                        out,
                        "[FS] binary file {} ({}) - use 'cat --hex {}' or 'xxd {}'",
                        target, ssz, target, target
                    );
                    return;
                }
            }
            offset += got as u64;
            pending.push_str(&String::from_utf8_lossy(&chunk[..got]));
            while let Some(nl) = pending.find('\n') {
                let raw_line = pending[..nl].strip_suffix('\r').unwrap_or(&pending[..nl]);
                line_no += 1;
                if opts.number_lines {
                    let _ = writeln!(out, "{:>4}: {}", line_no, raw_line);
                } else {
                    let _ = writeln!(out, "{}", raw_line);
                }
                pending.drain(..=nl);
                if let Some(lim) = opts.head_limit {
                    if line_no >= lim {
                        truncated_lines = true;
                        break;
                    }
                }
            }
            if truncated_lines {
                let _ = writeln!(out, "... (stopped at {} lines)", line_no);
                return;
            }
        }
        if !pending.is_empty() {
            let clean = pending.strip_suffix('\r').unwrap_or(&pending);
            line_no += 1;
            if opts.number_lines {
                let _ = writeln!(out, "{:>4}: {}", line_no, clean);
            } else {
                let _ = writeln!(out, "{}", clean);
            }
        }
    }

    /// Kopiert eine Datei per Chunk-Streaming (`cp`/`mv`) über `VfsState` (`WriteProtectPolicy` aktiv!).
    #[inline(never)]
    fn copy_or_move_file(
        is_move: bool,
        src_arg: &str,
        dst_arg: &str,
        io: &mut FsCmdIo<'_>,
        out: &mut String,
    ) {
        let src = io.vfs.resolve(src_arg);
        let dst = io.vfs.resolve(dst_arg);
        let meta = match io.vfs.stat_path(&src, io.storage, io.usb, io.plat) {
            Ok(m) => m,
            Err(e) => {
                let _ = writeln!(out, "[FS] {}: {}", src, e.as_str());
                return;
            }
        };
        if meta.kind == FsNodeKind::Directory {
            let _ = writeln!(out, "[FS] {}: is a directory", src);
            return;
        }
        if meta.size > COPY_MAX_BYTES as u64 {
            let _ = writeln!(
                out,
                "[FS] file too large (> {} MiB)",
                COPY_MAX_BYTES / (1024 * 1024)
            );
            return;
        }
        let mut data = vec![0u8; meta.size as usize];
        let mut off = 0u64;
        while off < meta.size {
            let want = (meta.size - off).min(CAT_STREAM_CHUNK as u64) as usize;
            let got = match io.vfs.read_file_range(
                &src,
                off,
                &mut data[off as usize..off as usize + want],
                io.storage,
                io.usb,
                io.plat,
            ) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) => {
                    let _ = writeln!(out, "[FS] read {}: {}", src, e.as_str());
                    return;
                }
            };
            off += got as u64;
        }
        data.truncate(off as usize);
        if let Err(e) = io.vfs.write_file(&dst, &data, io.storage, io.usb, io.plat) {
            let _ = writeln!(out, "[FS] write {}: {}", dst, e.as_str());
            return;
        }
        if is_move {
            if let Err(e) = io.vfs.remove_file(&src, io.storage, io.usb, io.plat) {
                let _ = writeln!(out, "[FS] mv copied, but rm {} failed: {}", src, e.as_str());
                return;
            }
            let _ = writeln!(out, "[FS] mv ok: {} -> {} ({} B)", src, dst, data.len());
        } else {
            let _ = writeln!(out, "[FS] cp ok: {} -> {} ({} B)", src, dst, data.len());
        }
    }

    fn is_binary_preview(bytes: &[u8]) -> bool {
        let sample = &bytes[..bytes.len().min(512)];
        if sample.contains(&0x00) {
            return true;
        }
        let ctrl = sample
            .iter()
            .filter(|&&b| b < 0x20 && b != b'\n' && b != b'\r' && b != b'\t')
            .count();
        !sample.is_empty() && ctrl * 8 > sample.len()
    }

    fn fmt_bytes_short(bytes: u64, out: &mut String) {
        if bytes >= 1024 * 1024 * 1024 {
            let t = (bytes as u128 * 10) / (1024 * 1024 * 1024);
            let _ = write!(out, "{}.{}G", t / 10, t % 10);
        } else if bytes >= 1024 * 1024 {
            let t = (bytes as u128 * 10) / (1024 * 1024);
            let _ = write!(out, "{}.{}M", t / 10, t % 10);
        } else if bytes >= 1024 {
            let t = (bytes as u128 * 10) / 1024;
            let _ = write!(out, "{}.{}K", t / 10, t % 10);
        } else {
            let _ = write!(out, "{}B", bytes);
        }
    }

    fn format_hex_dump(bytes: &[u8], out: &mut String) {
        let show = bytes.len().min(256);
        for row in (0..show).step_by(16) {
            let chunk = &bytes[row..(row + 16).min(show)];
            let _ = write!(out, "  {:04X}:", row);
            for b in chunk {
                let _ = write!(out, " {:02X}", b);
            }
            for _ in chunk.len()..16 {
                out.push_str("   ");
            }
            out.push_str("  ");
            for &b in chunk {
                out.push(if matches!(b, 0x20..=0x7E) {
                    b as char
                } else {
                    '.'
                });
            }
            out.push('\n');
        }
    }

    /// Führt `pwd`, `cd`, `ls`, `cat`, `mount`, `umount`, `df`, `stat`, `mkdir`, `write`, `touch`, `rm`, `rmdir` aus.
    ///
    /// Gibt `Some(true)` zurück, wenn der Befehl hier behandelt wurde und der Prompt ggf.
    /// aktualisiert werden soll, `None`, wenn es kein Dateisystem-Befehl ist.
    #[inline(never)]
    pub fn try_execute_fs_command(
        cmd: &str,
        vfs: &mut VfsState,
        storage: &mut BlockSubsystem,
        usb: &mut UsbSubsystem,
        plat: &mut dyn HalPlatform,
        tty_srv: &mut TtySessionServer,
        mut emit: impl FnMut(&mut TtySessionServer, &str),
    ) -> Option<bool> {
        let (verb, rest) = match cmd.split_once(char::is_whitespace) {
            Some((v, r)) => (v, r.trim()),
            None => (cmd, ""),
        };
        let mut out = String::new();

        match verb {
            "pwd" => {
                let _ = writeln!(out, "{}", vfs.cwd());
                emit(tty_srv, &out);
                Some(false)
            }
            "cd" => {
                let target = if rest.is_empty() {
                    if vfs.find_mount_idx("/boot/efi").is_some() {
                        String::from("/boot/efi")
                    } else {
                        String::from("/")
                    }
                } else if rest == "-" {
                    String::from(vfs.prev_cwd())
                } else {
                    vfs.resolve(rest)
                };
                match vfs.stat_path(&target, storage, usb, plat) {
                    Ok(meta) if meta.kind == FsNodeKind::Directory => {
                        vfs.set_cwd(target);
                        Some(true)
                    }
                    Ok(_) => {
                        let _ = writeln!(out, "[FS] cd: not a directory: {}", target);
                        emit(tty_srv, &out);
                        Some(false)
                    }
                    Err(e) => {
                        let _ = writeln!(out, "[FS] cd {}: {}", target, e.as_str());
                        emit(tty_srv, &out);
                        Some(false)
                    }
                }
            }
            "ls" => {
                let mut long = false;
                let mut show_all = false;
                let mut path_arg = "";
                for tok in rest.split_whitespace() {
                    if tok == "-l" {
                        long = true;
                    } else if tok == "-a" {
                        show_all = true;
                    } else if tok == "-la" || tok == "-al" {
                        long = true;
                        show_all = true;
                    } else {
                        path_arg = tok;
                    }
                }
                let target = if path_arg.is_empty() {
                    String::from(vfs.cwd())
                } else {
                    vfs.resolve(path_arg)
                };
                let mut entries: Vec<FsDirEntry> = Vec::new();
                match vfs.read_dir(&target, storage, usb, plat, &mut entries) {
                    Ok(()) => {
                        entries.retain(|e| show_all || !e.name.starts_with('.'));
                        // In-Place-Shellsort (`O(1)` Stack, vermeidet `quicksort::<FsDirEntry>` = 2.456 B).
                        let mut gap = entries.len() / 2;
                        while gap > 0 {
                            for i in gap..entries.len() {
                                let mut j = i;
                                while j >= gap {
                                    let a = &entries[j - gap];
                                    let b = &entries[j];
                                    let ord = (a.kind != FsNodeKind::Directory)
                                        .cmp(&(b.kind != FsNodeKind::Directory))
                                        .then_with(|| a.name.cmp(&b.name));
                                    if ord == core::cmp::Ordering::Greater {
                                        entries.swap(j - gap, j);
                                        j -= gap;
                                    } else {
                                        break;
                                    }
                                }
                            }
                            gap /= 2;
                        }
                        if entries.is_empty() {
                            let _ = writeln!(out, "(empty)");
                        } else if long {
                            for e in &entries {
                                let tchar = if e.kind == FsNodeKind::Directory {
                                    'd'
                                } else {
                                    '-'
                                };
                                let rchar = if e.read_only_attr { 'r' } else { 'w' };
                                let mut ssz = String::new();
                                fmt_bytes_short(e.size, &mut ssz);
                                if let Some(ts) = e.modified {
                                    let _ = writeln!(
                                        out,
                                        "{}{} {:>7} {:04}-{:02}-{:02} {:02}:{:02} {}{}",
                                        tchar,
                                        rchar,
                                        ssz,
                                        ts.year,
                                        ts.month,
                                        ts.day,
                                        ts.hour,
                                        ts.minute,
                                        e.name,
                                        if e.kind == FsNodeKind::Directory {
                                            "/"
                                        } else {
                                            ""
                                        }
                                    );
                                } else {
                                    let _ = writeln!(
                                        out,
                                        "{}{} {:>7} ---- -- -- --:-- {}{}",
                                        tchar,
                                        rchar,
                                        ssz,
                                        e.name,
                                        if e.kind == FsNodeKind::Directory {
                                            "/"
                                        } else {
                                            ""
                                        }
                                    );
                                }
                            }
                        } else {
                            let mut line = String::new();
                            for e in &entries {
                                if !line.is_empty() && line.len() + e.name.len() + 2 > 100 {
                                    out.push_str(&line);
                                    out.push('\n');
                                    line.clear();
                                }
                                if !line.is_empty() {
                                    line.push_str("  ");
                                }
                                line.push_str(&e.name);
                                if e.kind == FsNodeKind::Directory {
                                    line.push('/');
                                }
                            }
                            if !line.is_empty() {
                                out.push_str(&line);
                                out.push('\n');
                            }
                        }
                    }
                    Err(ferrum_hal::fs::FsError::NotADirectory) => {
                        if let Ok(e) = vfs.stat_path(&target, storage, usb, plat) {
                            let mut ssz = String::new();
                            fmt_bytes_short(e.size, &mut ssz);
                            let _ = writeln!(out, "{} ({})", e.name, ssz);
                        }
                    }
                    Err(e) => {
                        let _ = writeln!(out, "[FS] ls {}: {}", target, e.as_str());
                    }
                }
                emit(tty_srv, &out);
                Some(false)
            }
            "cat" => {
                let mut hex_mode = false;
                let mut number_lines = false;
                let mut head_limit: Option<usize> = None;
                let mut path_arg = "";
                let mut it = rest.split_whitespace();
                while let Some(tok) = it.next() {
                    if tok == "--hex" {
                        hex_mode = true;
                    } else if tok == "-n" {
                        number_lines = true;
                    } else if tok == "--head" {
                        if let Some(n_str) = it.next() {
                            if let Ok(n) = n_str.parse::<usize>() {
                                head_limit = Some(n.max(1));
                            }
                        } else {
                            head_limit = Some(CAT_DEFAULT_MAX_LINES);
                        }
                    } else {
                        path_arg = tok;
                    }
                }
                if path_arg.is_empty() {
                    emit(tty_srv, "[FS] usage: cat <file> [-n] [--head N] [--hex]\n");
                    return Some(false);
                }
                let target = vfs.resolve(path_arg);
                let meta = match vfs.stat_path(&target, storage, usb, plat) {
                    Ok(m) => m,
                    Err(e) => {
                        let _ = writeln!(out, "[FS] cat {}: {}", target, e.as_str());
                        emit(tty_srv, &out);
                        return Some(false);
                    }
                };
                if meta.kind == FsNodeKind::Directory {
                    let _ = writeln!(out, "[FS] cat {}: is a directory", target);
                    emit(tty_srv, &out);
                    return Some(false);
                }
                let mut io = FsCmdIo {
                    vfs,
                    storage,
                    usb,
                    plat,
                };
                stream_cat_file(
                    &target,
                    CatOptions {
                        file_size: meta.size,
                        hex_mode,
                        number_lines,
                        head_limit,
                    },
                    &mut io,
                    &mut out,
                );
                emit(tty_srv, &out);
                Some(false)
            }
            "cp" | "mv" => {
                let mut it = rest.split_whitespace();
                if let (Some(src), Some(dst)) = (it.next(), it.next()) {
                    let mut io = FsCmdIo {
                        vfs,
                        storage,
                        usb,
                        plat,
                    };
                    copy_or_move_file(verb == "mv", src, dst, &mut io, &mut out);
                } else {
                    let _ = writeln!(out, "[FS] usage: {} <src> <dst>", verb);
                }
                emit(tty_srv, &out);
                Some(false)
            }
            "mount" => {
                if rest.is_empty() {
                    if vfs.mounts.is_empty() {
                        emit(tty_srv, "[FS] no active mounts\n");
                    } else {
                        for m in &vfs.mounts {
                            let _ = writeln!(
                                out,
                                "{} -> {} ({}, '{}', {})",
                                m.mountpoint,
                                m.device_name,
                                m.fs_kind.as_str(),
                                m.label,
                                m.mode.as_str()
                            );
                        }
                        emit(tty_srv, &out);
                    }
                    return Some(false);
                }
                let mut mode: Option<MountMode> = None;
                let mut args: Vec<&str> = Vec::new();
                for tok in rest.split_whitespace() {
                    if tok == "--rw" {
                        mode = Some(MountMode::ReadWrite);
                    } else if tok == "--ro" {
                        mode = Some(MountMode::ReadOnly);
                    } else {
                        args.push(tok);
                    }
                }
                if args.len() != 2 {
                    emit(
                        tty_srv,
                        "[FS] usage: mount [--ro|--rw] <part> <mountpoint>\n",
                    );
                    return Some(false);
                }
                let dev_spec = args[0];
                let mp = args[1];
                let Some((didx, Some(pidx))) = resolve_target(storage, dev_spec) else {
                    let _ = writeln!(out, "[FS] unknown partition '{}'", dev_spec);
                    emit(tty_srv, &out);
                    return Some(false);
                };
                let Some(pref) = storage.disks[didx].partition_ref(pidx) else {
                    emit(tty_srv, "[FS] invalid partition\n");
                    return Some(false);
                };
                match vfs.mount_partition(
                    crate::fs::MountRequest {
                        mountpoint: mp,
                        device_name: dev_spec,
                        pref,
                        requested_mode: mode,
                    },
                    storage,
                    usb,
                    plat,
                ) {
                    Ok((stats, actual_mode)) => {
                        let _ = writeln!(
                            out,
                            "[FS] mounted {} on {} ({}, '{}', {})",
                            dev_spec,
                            mp,
                            stats.kind.as_str(),
                            stats.label,
                            actual_mode.as_str()
                        );
                    }
                    Err(e) => {
                        let _ = writeln!(
                            out,
                            "[FS] mount {} -> {} failed: {}",
                            dev_spec,
                            mp,
                            e.as_str()
                        );
                    }
                }
                emit(tty_srv, &out);
                Some(false)
            }
            "umount" => {
                if rest.is_empty() {
                    emit(tty_srv, "[FS] usage: umount <mountpoint>\n");
                    return Some(false);
                }
                match vfs.unmount(rest, storage, usb, plat) {
                    Ok(()) => {
                        let _ = writeln!(out, "[FS] unmounted {}", rest);
                    }
                    Err(e) => {
                        let _ = writeln!(out, "[FS] umount {}: {}", rest, e.as_str());
                    }
                }
                emit(tty_srv, &out);
                Some(true)
            }
            "df" => {
                let _ = writeln!(
                    out,
                    "MOUNT        DEV      TYPE   MODE  CLUSTER     TOTAL      FREE LABEL"
                );
                for m in &mut vfs.mounts {
                    let mut io = crate::fs::KernelPartitionIo {
                        disks: &mut storage.disks,
                        usb,
                        plat,
                        pref: m.pref,
                        read_only: m.mode == MountMode::ReadOnly,
                    };
                    if let Ok(st) = m.volume.stats(&mut io) {
                        let mut tot_s = String::new();
                        let mut free_s = String::new();
                        fmt_bytes_short(
                            st.total_clusters as u64 * st.cluster_size_bytes as u64,
                            &mut tot_s,
                        );
                        if let Some(fc) = st.free_clusters {
                            fmt_bytes_short(fc as u64 * st.cluster_size_bytes as u64, &mut free_s);
                        } else {
                            free_s.push_str("n/a");
                        }
                        let _ = writeln!(
                            out,
                            "{:<12} {:<8} {:<6} {:<5} {:>6}B {:>9} {:>9} {}",
                            m.mountpoint,
                            m.device_name,
                            st.kind.as_str(),
                            m.mode.as_str(),
                            st.cluster_size_bytes,
                            tot_s,
                            free_s,
                            st.label
                        );
                    }
                }
                emit(tty_srv, &out);
                Some(false)
            }
            "stat" => {
                if rest.is_empty() {
                    emit(tty_srv, "[FS] usage: stat <path>\n");
                    return Some(false);
                }
                let target = vfs.resolve(rest);
                match vfs.stat_path(&target, storage, usb, plat) {
                    Ok(e) => {
                        let _ = writeln!(
                            out,
                            "[FS] {} kind={:?} size={}B ro={} hidden={}",
                            target, e.kind, e.size, e.read_only_attr, e.hidden_attr
                        );
                    }
                    Err(e) => {
                        let _ = writeln!(out, "[FS] stat {}: {}", target, e.as_str());
                    }
                }
                emit(tty_srv, &out);
                Some(false)
            }
            "mkdir" => {
                if rest.is_empty() {
                    emit(tty_srv, "[FS] usage: mkdir <dir>\n");
                    return Some(false);
                }
                let target = vfs.resolve(rest);
                match vfs.create_dir(&target, storage, usb, plat) {
                    Ok(()) => {
                        let _ = writeln!(out, "[FS] mkdir ok: {}", target);
                    }
                    Err(e) => {
                        let _ = writeln!(out, "[FS] mkdir {}: {}", target, e.as_str());
                    }
                }
                emit(tty_srv, &out);
                Some(false)
            }
            "touch" => {
                if rest.is_empty() {
                    emit(tty_srv, "[FS] usage: touch <file>\n");
                    return Some(false);
                }
                let target = vfs.resolve(rest);
                match vfs.write_file(&target, b"", storage, usb, plat) {
                    Ok(()) => {
                        let _ = writeln!(out, "[FS] touch ok: {}", target);
                    }
                    Err(e) => {
                        let _ = writeln!(out, "[FS] touch {}: {}", target, e.as_str());
                    }
                }
                emit(tty_srv, &out);
                Some(false)
            }
            "write" => {
                let Some((path_tok, content)) = rest.split_once(char::is_whitespace) else {
                    emit(tty_srv, "[FS] usage: write <file> <text...>\n");
                    return Some(false);
                };
                let target = vfs.resolve(path_tok);
                let mut payload = String::from(content.trim_start());
                payload.push('\n');
                match vfs.write_file(&target, payload.as_bytes(), storage, usb, plat) {
                    Ok(()) => {
                        let _ = writeln!(out, "[FS] wrote {} bytes to {}", payload.len(), target);
                    }
                    Err(e) => {
                        let _ = writeln!(out, "[FS] write {}: {}", target, e.as_str());
                    }
                }
                emit(tty_srv, &out);
                Some(false)
            }
            "rm" => {
                if rest.is_empty() {
                    emit(tty_srv, "[FS] usage: rm <file>\n");
                    return Some(false);
                }
                let target = vfs.resolve(rest);
                match vfs.remove_file(&target, storage, usb, plat) {
                    Ok(()) => {
                        let _ = writeln!(out, "[FS] rm ok: {}", target);
                    }
                    Err(e) => {
                        let _ = writeln!(out, "[FS] rm {}: {}", target, e.as_str());
                    }
                }
                emit(tty_srv, &out);
                Some(false)
            }
            "rmdir" => {
                if rest.is_empty() {
                    emit(tty_srv, "[FS] usage: rmdir <dir>\n");
                    return Some(false);
                }
                let target = vfs.resolve(rest);
                match vfs.remove_dir(&target, storage, usb, plat) {
                    Ok(()) => {
                        let _ = writeln!(out, "[FS] rmdir ok: {}", target);
                    }
                    Err(e) => {
                        let _ = writeln!(out, "[FS] rmdir {}: {}", target, e.as_str());
                    }
                }
                emit(tty_srv, &out);
                Some(false)
            }
            _ => None,
        }
    }
}

#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
pub use active::try_execute_fs_command;
