//! Synthetische ELF64- und PE32/PE32+-Test-Fixtures für Unit-Tests und `--self-test`.

use std::path::Path;

/// Beschreibt eine synthetische Funktion in `.text` für den ELF64-Builder.
pub struct SynthFunc<'a> {
    pub name: &'a str,
    pub code: &'a [u8],
    pub st_type: u8,
    pub explicit_size: Option<u64>,
}

/// Beschreibt ein synthetisches Objekt-Symbol (z. B. in `.bss` oder `.rodata`).
pub struct SynthSym<'a> {
    pub name: &'a str,
    pub section_index: u16,
    pub value: u64,
    pub size: u64,
    pub st_type: u8,
    pub global: bool,
}

const SHT_PROGBITS: u32 = 1;
const SHT_SYMTAB: u32 = 2;
const SHT_STRTAB: u32 = 3;
const SHT_NOBITS: u32 = 8;

const SHF_WRITE: u64 = 1;
const SHF_ALLOC: u64 = 2;
const SHF_EXECINSTR: u64 = 4;

pub const STT_NOTYPE: u8 = 0;
pub const STT_OBJECT: u8 = 1;
pub const STT_FUNC: u8 = 2;

/// Baut ein minimales gültiges ELF64-x86_64-Binary mit `.text`, `.rodata`, `.data`, `.bss`,
/// `.symtab`, `.strtab` und `.shstrtab`.
pub fn build_elf64_x86_64(
    funcs: &[SynthFunc<'_>],
    extra_syms: &[SynthSym<'_>],
    rodata: &[u8],
    data_sec: &[u8],
    bss_size: u64,
    stack_symbols: Option<(u64, u64, u64)>,
) -> Vec<u8> {
    let text_vaddr: u64 = 0xFFFF_FFFF_8400_1000;
    let rodata_vaddr: u64 = 0xFFFF_FFFF_8401_0000;
    let data_vaddr: u64 = 0xFFFF_FFFF_8402_0000;
    let bss_vaddr: u64 = 0xFFFF_FFFF_8403_0000;

    let mut text_bytes = Vec::new();
    let mut func_spans = Vec::with_capacity(funcs.len());
    for f in funcs {
        let start = text_vaddr + text_bytes.len() as u64;
        text_bytes.extend_from_slice(f.code);
        let size = f.explicit_size.unwrap_or(f.code.len() as u64);
        func_spans.push((f.name, start, size, f.st_type));
    }

    let mut strtab = vec![0u8];
    let mut push_str = |s: &str| -> u32 {
        let off = strtab.len() as u32;
        strtab.extend_from_slice(s.as_bytes());
        strtab.push(0);
        off
    };

    let mut symtab_entries: Vec<[u8; 24]> = Vec::new();
    // Null-Symbol (Index 0).
    symtab_entries.push([0u8; 24]);

    let mut encode_sym = |name: &str, bind: u8, st_type: u8, shndx: u16, value: u64, size: u64| {
        let st_name = push_str(name);
        let st_info = (bind << 4) | (st_type & 0x0f);
        let mut entry = [0u8; 24];
        entry[0..4].copy_from_slice(&st_name.to_le_bytes());
        entry[4] = st_info;
        entry[5] = 0;
        entry[6..8].copy_from_slice(&shndx.to_le_bytes());
        entry[8..16].copy_from_slice(&value.to_le_bytes());
        entry[16..24].copy_from_slice(&size.to_le_bytes());
        symtab_entries.push(entry);
    };

    // Sektion 1 = .text, 2 = .rodata, 3 = .data, 4 = .bss, 5 = .symtab, 6 = .strtab, 7 = .shstrtab
    for (name, addr, sz, st_type) in &func_spans {
        encode_sym(name, 1, *st_type, 1, *addr, *sz);
    }
    if let Some((guard, bottom, top)) = stack_symbols {
        encode_sym("__stack_guard_page", 1, STT_NOTYPE, 4, guard, 0);
        encode_sym("__stack_bottom", 1, STT_NOTYPE, 4, bottom, 0);
        encode_sym("__stack_top", 1, STT_NOTYPE, 4, top, 0);
    }
    for s in extra_syms {
        let bind = if s.global { 1 } else { 0 };
        encode_sym(s.name, bind, s.st_type, s.section_index, s.value, s.size);
    }

    let mut symtab_bytes = Vec::with_capacity(symtab_entries.len() * 24);
    for e in &symtab_entries {
        symtab_bytes.extend_from_slice(e);
    }

    let mut shstrtab = vec![0u8];
    let mut push_shname = |s: &str| -> u32 {
        let off = shstrtab.len() as u32;
        shstrtab.extend_from_slice(s.as_bytes());
        shstrtab.push(0);
        off
    };
    let n_text = push_shname(".text");
    let n_rodata = push_shname(".rodata");
    let n_data = push_shname(".data");
    let n_bss = push_shname(".bss");
    let n_symtab = push_shname(".symtab");
    let n_strtab = push_shname(".strtab");
    let n_shstrtab = push_shname(".shstrtab");

    // Layout: ELF64 header (64 B) + Sektion-Daten + Section-Header-Tabelle (8 * 64 B)
    let mut out = vec![0u8; 64];

    let text_off = out.len() as u64;
    out.extend_from_slice(&text_bytes);
    let rodata_off = out.len() as u64;
    out.extend_from_slice(rodata);
    let data_off = out.len() as u64;
    out.extend_from_slice(data_sec);
    let bss_off = out.len() as u64;
    while out.len() % 8 != 0 {
        out.push(0);
    }
    let symtab_off = out.len() as u64;
    out.extend_from_slice(&symtab_bytes);
    let strtab_off = out.len() as u64;
    out.extend_from_slice(&strtab);
    let shstrtab_off = out.len() as u64;
    out.extend_from_slice(&shstrtab);
    while out.len() % 8 != 0 {
        out.push(0);
    }
    let shoff = out.len() as u64;

    // ELF64 Header
    out[0..4].copy_from_slice(b"\x7fELF");
    out[4] = 2; // ELFCLASS64
    out[5] = 1; // ELFDATA2LSB
    out[6] = 1; // EV_CURRENT
    out[16..18].copy_from_slice(&2u16.to_le_bytes()); // ET_EXEC
    out[18..20].copy_from_slice(&62u16.to_le_bytes()); // EM_X86_64
    out[20..24].copy_from_slice(&1u32.to_le_bytes()); // EV_CURRENT
    out[24..32].copy_from_slice(&text_vaddr.to_le_bytes()); // e_entry
    out[40..48].copy_from_slice(&shoff.to_le_bytes()); // e_shoff
    out[52..54].copy_from_slice(&64u16.to_le_bytes()); // e_ehsize
    out[58..60].copy_from_slice(&64u16.to_le_bytes()); // e_shentsize
    out[60..62].copy_from_slice(&8u16.to_le_bytes()); // e_shnum
    out[62..64].copy_from_slice(&7u16.to_le_bytes()); // e_shstrndx

    #[allow(clippy::too_many_arguments)]
    fn push_shdr(
        out: &mut Vec<u8>,
        sh_name: u32,
        sh_type: u32,
        sh_flags: u64,
        sh_addr: u64,
        sh_offset: u64,
        sh_size: u64,
        sh_link: u32,
        sh_info: u32,
        sh_addralign: u64,
        sh_entsize: u64,
    ) {
        out.extend_from_slice(&sh_name.to_le_bytes());
        out.extend_from_slice(&sh_type.to_le_bytes());
        out.extend_from_slice(&sh_flags.to_le_bytes());
        out.extend_from_slice(&sh_addr.to_le_bytes());
        out.extend_from_slice(&sh_offset.to_le_bytes());
        out.extend_from_slice(&sh_size.to_le_bytes());
        out.extend_from_slice(&sh_link.to_le_bytes());
        out.extend_from_slice(&sh_info.to_le_bytes());
        out.extend_from_slice(&sh_addralign.to_le_bytes());
        out.extend_from_slice(&sh_entsize.to_le_bytes());
    }

    // 0: SHT_NULL
    push_shdr(&mut out, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0);
    // 1: .text
    push_shdr(
        &mut out,
        n_text,
        SHT_PROGBITS,
        SHF_ALLOC | SHF_EXECINSTR,
        text_vaddr,
        text_off,
        text_bytes.len() as u64,
        0,
        0,
        16,
        0,
    );
    // 2: .rodata
    push_shdr(
        &mut out,
        n_rodata,
        SHT_PROGBITS,
        SHF_ALLOC,
        rodata_vaddr,
        rodata_off,
        rodata.len() as u64,
        0,
        0,
        8,
        0,
    );
    // 3: .data
    push_shdr(
        &mut out,
        n_data,
        SHT_PROGBITS,
        SHF_ALLOC | SHF_WRITE,
        data_vaddr,
        data_off,
        data_sec.len() as u64,
        0,
        0,
        8,
        0,
    );
    // 4: .bss
    push_shdr(
        &mut out,
        n_bss,
        SHT_NOBITS,
        SHF_ALLOC | SHF_WRITE,
        bss_vaddr,
        bss_off,
        bss_size,
        0,
        0,
        16,
        0,
    );
    // 5: .symtab (sh_link = 6 -> .strtab, sh_info = 1 -> alle Symbole sind global)
    push_shdr(
        &mut out,
        n_symtab,
        SHT_SYMTAB,
        0,
        0,
        symtab_off,
        symtab_bytes.len() as u64,
        6,
        1,
        8,
        24,
    );
    // 6: .strtab
    push_shdr(
        &mut out,
        n_strtab,
        SHT_STRTAB,
        0,
        0,
        strtab_off,
        strtab.len() as u64,
        0,
        0,
        1,
        0,
    );
    // 7: .shstrtab
    push_shdr(
        &mut out,
        n_shstrtab,
        SHT_STRTAB,
        0,
        0,
        shstrtab_off,
        shstrtab.len() as u64,
        0,
        0,
        1,
        0,
    );

    out
}

/// Baut ein gestripptes ELF64 mit nur `PT_LOAD` (`PF_R | PF_X`) ohne Section-Header (`e_shnum = 0`),
/// analog zu signierten Ring-3-`.elf`-Dateien aus `scripts/sign-user-elf.py`.
pub fn build_stripped_ring3_elf64(code: &[u8]) -> Vec<u8> {
    let header_and_phdr_end = 64 + 56;
    let code_off = 0x1000usize;
    let vaddr: u64 = 0x0040_1000;
    let mut out = vec![0u8; code_off + code.len()];
    out[code_off..code_off + code.len()].copy_from_slice(code);

    out[0..4].copy_from_slice(b"\x7fELF");
    out[4] = 2;
    out[5] = 1;
    out[6] = 1;
    out[16..18].copy_from_slice(&2u16.to_le_bytes()); // ET_EXEC
    out[18..20].copy_from_slice(&62u16.to_le_bytes()); // EM_X86_64
    out[20..24].copy_from_slice(&1u32.to_le_bytes());
    out[24..32].copy_from_slice(&vaddr.to_le_bytes());
    out[32..40].copy_from_slice(&64u64.to_le_bytes()); // e_phoff
    out[52..54].copy_from_slice(&64u16.to_le_bytes());
    out[54..56].copy_from_slice(&56u16.to_le_bytes()); // e_phentsize
    out[56..58].copy_from_slice(&1u16.to_le_bytes()); // e_phnum

    // PT_LOAD (p_type = 1, p_flags = PF_R | PF_X = 5)
    let ph = &mut out[64..header_and_phdr_end];
    ph[0..4].copy_from_slice(&1u32.to_le_bytes());
    ph[4..8].copy_from_slice(&5u32.to_le_bytes());
    ph[8..16].copy_from_slice(&(code_off as u64).to_le_bytes());
    ph[16..24].copy_from_slice(&vaddr.to_le_bytes());
    ph[24..32].copy_from_slice(&vaddr.to_le_bytes());
    ph[32..40].copy_from_slice(&(code.len() as u64).to_le_bytes());
    ph[40..48].copy_from_slice(&(code.len() as u64).to_le_bytes());
    ph[48..56].copy_from_slice(&0x1000u64.to_le_bytes());

    out
}

/// Baut ein minimales gültiges PE32 (`pe64 = false`) oder PE32+ (`pe64 = true`) EFI-Binary
/// mit `.text`-Sektion.
pub fn build_pe_image(pe64: bool, text_code: &[u8]) -> Vec<u8> {
    let pe_off = 0x80usize;
    let opt_size: u16 = if pe64 { 112 + 16 * 8 } else { 96 + 16 * 8 };
    let headers_raw_end = pe_off + 24 + opt_size as usize + 40;
    let text_raw_off = 0x400usize;
    let text_raw_size = text_code.len().max(1).div_ceil(0x200) * 0x200;
    let mut out = vec![0u8; text_raw_off.max(headers_raw_end) + text_raw_size];

    // DOS Header + e_lfanew
    out[0..2].copy_from_slice(b"MZ");
    out[0x3c..0x40].copy_from_slice(&(pe_off as u32).to_le_bytes());

    // PE Signature
    out[pe_off..pe_off + 4].copy_from_slice(b"PE\0\0");
    let coff = pe_off + 4;
    let machine: u16 = if pe64 { 0x8664 } else { 0x014c };
    out[coff..coff + 2].copy_from_slice(&machine.to_le_bytes());
    out[coff + 2..coff + 4].copy_from_slice(&1u16.to_le_bytes()); // NumberOfSections = 1
    out[coff + 16..coff + 18].copy_from_slice(&opt_size.to_le_bytes());
    out[coff + 18..coff + 20].copy_from_slice(&0x0202u16.to_le_bytes()); // EXECUTABLE_IMAGE | 32BIT/LARGE

    let opt = coff + 20;
    let magic: u16 = if pe64 { 0x020b } else { 0x010b };
    out[opt..opt + 2].copy_from_slice(&magic.to_le_bytes());
    out[opt + 16..opt + 20].copy_from_slice(&0x1000u32.to_le_bytes()); // AddressOfEntryPoint
    out[opt + 20..opt + 24].copy_from_slice(&0x1000u32.to_le_bytes()); // BaseOfCode
    if pe64 {
        out[opt + 24..opt + 32].copy_from_slice(&0x1_0000u64.to_le_bytes()); // ImageBase
        out[opt + 32..opt + 36].copy_from_slice(&0x1000u32.to_le_bytes()); // SectionAlignment
        out[opt + 36..opt + 40].copy_from_slice(&0x200u32.to_le_bytes()); // FileAlignment
        out[opt + 56..opt + 60].copy_from_slice(&0x2000u32.to_le_bytes()); // SizeOfImage
        out[opt + 60..opt + 64].copy_from_slice(&(text_raw_off as u32).to_le_bytes()); // SizeOfHeaders
        out[opt + 68..opt + 70].copy_from_slice(&10u16.to_le_bytes()); // Subsystem EFI_APP
        out[opt + 108..opt + 112].copy_from_slice(&16u32.to_le_bytes()); // NumberOfRvaAndSizes
    } else {
        out[opt + 24..opt + 28].copy_from_slice(&0x1000u32.to_le_bytes()); // BaseOfData
        out[opt + 28..opt + 32].copy_from_slice(&0x1_0000u32.to_le_bytes()); // ImageBase
        out[opt + 32..opt + 36].copy_from_slice(&0x1000u32.to_le_bytes()); // SectionAlignment
        out[opt + 36..opt + 40].copy_from_slice(&0x200u32.to_le_bytes()); // FileAlignment
        out[opt + 56..opt + 60].copy_from_slice(&0x2000u32.to_le_bytes()); // SizeOfImage
        out[opt + 60..opt + 64].copy_from_slice(&(text_raw_off as u32).to_le_bytes());
        out[opt + 68..opt + 70].copy_from_slice(&10u16.to_le_bytes()); // Subsystem EFI_APP
        out[opt + 92..opt + 96].copy_from_slice(&16u32.to_le_bytes()); // NumberOfRvaAndSizes
    }

    // Section Header ".text"
    let sh = opt + opt_size as usize;
    out[sh..sh + 5].copy_from_slice(b".text");
    out[sh + 8..sh + 12].copy_from_slice(&(text_code.len() as u32).to_le_bytes()); // VirtualSize
    out[sh + 12..sh + 16].copy_from_slice(&0x1000u32.to_le_bytes()); // VirtualAddress
    out[sh + 16..sh + 20].copy_from_slice(&(text_raw_size as u32).to_le_bytes()); // SizeOfRawData
    out[sh + 20..sh + 24].copy_from_slice(&(text_raw_off as u32).to_le_bytes()); // PointerToRawData
    out[sh + 36..sh + 40].copy_from_slice(&0x6000_0020u32.to_le_bytes()); // CNT_CODE | MEM_EXECUTE | MEM_READ

    out[text_raw_off..text_raw_off + text_code.len()].copy_from_slice(text_code);
    out
}

/// Erstellt eine komplette synthetische FerrumOS-Workspace-Struktur für `--self-test`.
pub fn write_selftest_workspace(root: &Path) -> Result<(), String> {
    let paths = [
        root.join("target/x86_64-unknown-none-core2/release"),
        root.join("target/x86_64-unknown-none-ivy/release"),
        root.join("target/kernel-a1425/x86_64-unknown-none-ivy/release"),
        root.join("target/x86_64-unknown-none-broadwell/release"),
        root.join("target/userutils"),
        root.join("target/drivers"),
    ];
    for p in &paths {
        std::fs::create_dir_all(p).map_err(|e| {
            format!(
                "Self-Test-Verzeichnis '{}' fehlgeschlagen: {e}",
                p.display()
            )
        })?;
    }

    // Kernel-Code mit sub rsp, 0x80; ret + allen 22 sauberen IRQ-Stubs
    let kernel_main_code = [0x48, 0x81, 0xec, 0x80, 0x00, 0x00, 0x00, 0xc3];
    let clean_irq = [0x50u8, 0x58, 0x48, 0xcf]; // push rax; pop rax; iretq
    let irq_names = [
        "irq_stub_apic_timer",
        "irq_stub_ipi_resched",
        "irq_stub_ipi_tlb",
        "irq_stub_apic_spurious",
        "irq_stub_apic_error",
        "irq_stub_pic_spurious",
        "irq_stub_pci_0",
        "irq_stub_pci_1",
        "irq_stub_pci_2",
        "irq_stub_pci_3",
        "irq_stub_pci_4",
        "irq_stub_pci_5",
        "irq_stub_pci_6",
        "irq_stub_pci_7",
        "irq_stub_pci_8",
        "irq_stub_pci_9",
        "irq_stub_pci_10",
        "irq_stub_pci_11",
        "irq_stub_pci_12",
        "irq_stub_pci_13",
        "irq_stub_pci_14",
        "irq_stub_pci_15",
    ];
    let mut funcs = vec![SynthFunc {
        name: "kernel_main",
        code: &kernel_main_code,
        st_type: STT_FUNC,
        explicit_size: None,
    }];
    for nm in &irq_names {
        funcs.push(SynthFunc {
            name: nm,
            code: &clean_irq,
            st_type: STT_NOTYPE,
            explicit_size: Some(0),
        });
    }
    let extra = [SynthSym {
        name: "_ZN13ferrum_kernel9BIG_TABLE17h1234567890abcdefE",
        section_index: 4,
        value: 0xFFFF_FFFF_8403_0000,
        size: 1024,
        st_type: STT_OBJECT,
        global: true,
    }];
    let stack_syms = Some((
        0xFFFF_FFFF_8404_0000,
        0xFFFF_FFFF_8404_1000,
        0xFFFF_FFFF_8404_5000,
    ));
    let kernel_elf = build_elf64_x86_64(&funcs, &extra, &[1, 2, 3, 4], &[5, 6], 8192, stack_syms);

    std::fs::write(root.join(crate::cache::KERNEL_A1181_REL), &kernel_elf)
        .map_err(|e| e.to_string())?;
    std::fs::write(root.join(crate::cache::KERNEL_A1278_REL), &kernel_elf)
        .map_err(|e| e.to_string())?;
    std::fs::write(root.join(crate::cache::KERNEL_A1425_REL), &kernel_elf)
        .map_err(|e| e.to_string())?;
    std::fs::write(root.join(crate::cache::KERNEL_A1502_REL), &kernel_elf)
        .map_err(|e| e.to_string())?;

    // PE32 / PE32+ Bootloader
    std::fs::write(
        root.join(crate::cache::BOOTIA32_REL),
        build_pe_image(false, &[0x90, 0xc3]),
    )
    .map_err(|e| e.to_string())?;
    std::fs::write(
        root.join(crate::cache::BOOTX64_REL),
        build_pe_image(true, &[0x90, 0xc3]),
    )
    .map_err(|e| e.to_string())?;

    // 13 Ring-3-ELFs (9 Utilities inkl. install.elf + 4 Treiber)
    let ring3_elf = build_stripped_ring3_elf64(&[0x0f, 0xbd, 0xc0, 0xc3]); // bsrl %eax, %eax; ret
    for util in [
        "coreutils.elf",
        "shellutils.elf",
        "procutils.elf",
        "fsutils.elf",
        "hwutils.elf",
        "cpuutils.elf",
        "kbdutils.elf",
        "hudutils.elf",
        "install.elf",
    ] {
        std::fs::write(
            root.join(crate::cache::USERUTILS_DIR_REL).join(util),
            &ring3_elf,
        )
        .map_err(|e| e.to_string())?;
    }
    for drv in [
        "usb-drv.elf",
        "storage-drv.elf",
        "vfs-server.elf",
        "audio-drv.elf",
    ] {
        std::fs::write(
            root.join(crate::cache::DRIVERS_DIR_REL).join(drv),
            &ring3_elf,
        )
        .map_err(|e| e.to_string())?;
    }

    Ok(())
}
