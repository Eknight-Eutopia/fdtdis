use libfdt_rs::{Fdt, FdtNode};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs::File;
use std::io::Write as _;

fn escape_dts_string(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t")
}

fn is_printable_dts_string_byte(b: u8) -> bool {
    matches!(b, 0x20..=0x7e | b'\t')
}

fn decode_nul_strings(bytes: &[u8]) -> Option<Vec<String>> {
    if bytes.is_empty() || *bytes.last()? != 0 {
        return None;
    }

    let mut out = Vec::new();
    let mut start = 0usize;

    for (idx, b) in bytes.iter().enumerate() {
        if *b != 0 {
            continue;
        }

        if idx == start {
            return None;
        }

        let part = &bytes[start..idx];
        if !part.iter().all(|b| is_printable_dts_string_byte(*b)) {
            return None;
        }

        out.push(std::str::from_utf8(part).ok()?.to_string());
        start = idx + 1;
    }

    if out.is_empty() || start != bytes.len() {
        None
    } else {
        Some(out)
    }
}

fn bytes_to_u32_cells(bytes: &[u8]) -> Option<Vec<u32>> {
    if bytes.is_empty() || bytes.len() % 4 != 0 {
        return None;
    }

    Some(
        bytes
            .chunks_exact(4)
            .map(|c| u32::from_be_bytes([c[0], c[1], c[2], c[3]]))
            .collect(),
    )
}

fn format_u32_cells(bytes: &[u8]) -> Option<String> {
    let cells = bytes_to_u32_cells(bytes)?;
    let items = cells
        .iter()
        .map(|v| format!("0x{:x}", v))
        .collect::<Vec<_>>()
        .join(" ");
    Some(format!("<{}>", items))
}

fn node_ref_from_path(path: &str, path_to_label: &HashMap<String, String>) -> String {
    match path_to_label.get(path) {
        Some(label) => format!("&{label}"),
        None => format!("&{{{path}}}"),
    }
}

fn is_short_symbol_alias(label: &str) -> bool {
    let Some(first) = label.chars().next() else {
        return false;
    };

    if !first.is_ascii_uppercase() {
        return false;
    }

    let mut saw_digit = false;
    let mut saw_letter_after_digit = false;

    for c in label.chars().skip(1) {
        if c == '_' {
            break;
        }

        if c.is_ascii_digit() {
            saw_digit = true;
            continue;
        }

        if saw_digit && c.is_ascii_uppercase() {
            saw_letter_after_digit = true;
            continue;
        }

        return false;
    }

    saw_digit && saw_letter_after_digit
}

fn label_preference_score(label: &str) -> i32 {
    let mut score = 0;

    if label.starts_with("VDD_") {
        score += 100;
    }

    if label.starts_with("pm_") {
        score += 60;
    }

    if label.ends_with("_bus") {
        if label.chars().any(|c| c.is_ascii_digit()) {
            score += 15;
        } else {
            score -= 10;
        }
    }

    if label.starts_with("mdss_0_") || label.starts_with("mdss_1_") {
        score -= 20;
    }

    if is_short_symbol_alias(label) {
        score -= 40;
    }

    score
}

fn reorder_labels(labels: &[String]) -> Vec<String> {
    let mut indexed: Vec<(usize, &String)> = labels.iter().enumerate().collect();
    indexed.sort_by(|(idx_a, a), (idx_b, b)| {
        label_preference_score(b)
            .cmp(&label_preference_score(a))
            .then_with(|| b.len().cmp(&a.len()))
            .then_with(|| idx_a.cmp(idx_b))
    });

    indexed.into_iter().map(|(_, label)| label.clone()).collect()
}

fn collect_symbol_labels(fdt: &Fdt) -> Result<HashMap<String, Vec<String>>, String> {
    let mut path_to_labels: HashMap<String, Vec<String>> = HashMap::new();

    let Ok(symbols_node) = fdt.get_node("/__symbols__") else {
        return Ok(path_to_labels);
    };

    for prop in symbols_node
        .properties_iter()
        .map_err(|e| format!("__symbols__.properties_iter failed: {:?}", e))?
    {
        let path = unsafe { prop.data_as_str() }.to_string();
        path_to_labels
            .entry(path)
            .or_default()
            .push(prop.name().to_string());
    }

    for labels in path_to_labels.values_mut() {
        *labels = reorder_labels(labels);
    }

    Ok(path_to_labels)
}

fn primary_labels(path_to_labels: &HashMap<String, Vec<String>>) -> HashMap<String, String> {
    path_to_labels
        .iter()
        .filter_map(|(path, labels)| labels.first().map(|label| (path.clone(), label.clone())))
        .collect()
}

fn parent_path(path: &str) -> Option<String> {
    if path == "/" {
        return None;
    }

    let path = path.trim_end_matches('/');
    let idx = path.rfind('/')?;

    if idx == 0 {
        Some("/".to_string())
    } else {
        Some(path[..idx].to_string())
    }
}

fn read_u32_prop(node: &FdtNode<'_>, name: &str) -> Option<u32> {
    let prop = node.get_property(name).ok()?;
    let bytes = prop.raw_bytes();
    if bytes.len() < 4 {
        return None;
    }

    Some(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn collect_phandles(node: &FdtNode<'_>, out: &mut HashMap<u32, String>) -> Result<(), String> {
    let path = node.path().map_err(|e| format!("node.path failed: {:?}", e))?;

    for prop in node
        .properties_iter()
        .map_err(|e| format!("properties_iter failed: {:?}", e))?
    {
        let name = prop.name();
        if name == "phandle" || name == "linux,phandle" {
            let bytes = prop.raw_bytes();
            if bytes.len() >= 4 {
                let phandle = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
                out.insert(phandle, path.clone());
            }
        }
    }

    for child in node
        .subnodes_iter()
        .map_err(|e| format!("subnodes_iter failed: {:?}", e))?
    {
        collect_phandles(&child, out)?;
    }

    Ok(())
}

fn find_interrupt_parent_path(
    node: &FdtNode<'_>,
    phandle_to_path: &HashMap<u32, String>,
) -> Option<String> {
    let mut cur_path = node.path().ok()?;

    loop {
        let cur_node = node.fdt().get_node(&cur_path).ok()?;

        if let Ok(prop) = cur_node.get_property("interrupt-parent") {
            let bytes = prop.raw_bytes();
            if bytes.len() >= 4 {
                let phandle = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
                if let Some(path) = phandle_to_path.get(&phandle) {
                    return Some(path.clone());
                }
            }
        }

        match parent_path(&cur_path) {
            Some(p) => cur_path = p,
            None => break,
        }
    }

    None
}

fn interrupt_cells_for_node(
    node: &FdtNode<'_>,
    phandle_to_path: &HashMap<u32, String>,
) -> Option<usize> {
    let intc_path = find_interrupt_parent_path(node, phandle_to_path)?;
    let intc_node = node.fdt().get_node(&intc_path).ok()?;
    let cells = read_u32_prop(&intc_node, "#interrupt-cells")?;
    Some(cells as usize)
}

fn format_interrupts(
    node: &FdtNode<'_>,
    bytes: &[u8],
    phandle_to_path: &HashMap<u32, String>,
) -> Option<String> {
    let cells = bytes_to_u32_cells(bytes)?;
    let irq_cells = interrupt_cells_for_node(node, phandle_to_path)?;

    if irq_cells == 0 || cells.len() % irq_cells != 0 {
        return format_u32_cells(bytes);
    }

    let groups = cells
        .chunks(irq_cells)
        .map(|group| {
            format!(
                "<{}>",
                group
                    .iter()
                    .map(|v| format!("0x{:x}", v))
                    .collect::<Vec<_>>()
                    .join(" ")
            )
        })
        .collect::<Vec<_>>()
        .join(", ");

    Some(groups)
}

fn phandle_array_specifier_prop(name: &str) -> Option<&'static str> {
    match name {
        "clocks" => Some("#clock-cells"),
        "interconnects" => Some("#interconnect-cells"),
        "iommus" => Some("#iommu-cells"),
        "mboxes" => Some("#mbox-cells"),
        "io-channels" => Some("#io-channel-cells"),
        "io-backends" => Some("#io-backend-cells"),
        "dmas" => Some("#dma-cells"),
        "power-domains" => Some("#power-domain-cells"),
        "hwlocks" => Some("#hwlock-cells"),
        "nvmem-cells" => Some("#nvmem-cell-cells"),
        "phys" => Some("#phy-cells"),
        "pwms" => Some("#pwm-cells"),
        "resets" => Some("#reset-cells"),
        "msi-parent" => Some("#msi-cells"),
        "access-controllers" => Some("#access-controller-cells"),
        "pses" => Some("#pse-cells"),
        "interrupts-extended" => Some("#interrupt-cells"),
        "gpio" | "gpios" => Some("#gpio-cells"),
        _ if name.ends_with("-gpio") || name.ends_with("-gpios") => Some("#gpio-cells"),
        _ if name.ends_with("-supply") => Some(""),
        _ if matches!(
            name,
            "extcon"
                | "wakeup-parent"
                | "pinctrl-0"
                | "pinctrl-1"
                | "pinctrl-2"
                | "pinctrl-3"
                | "pinctrl-4"
                | "pinctrl-5"
                | "pinctrl-6"
                | "pinctrl-7"
                | "pinctrl-8"
                | "leds"
                | "backlight"
                | "panel"
                | "power-supplies"
        ) => Some(""),
        _ => None,
    }
}

fn format_phandle_array(
    node: &FdtNode<'_>,
    prop_name: &str,
    bytes: &[u8],
    phandle_to_path: &HashMap<u32, String>,
    path_to_label: &HashMap<String, String>,
) -> Option<String> {
    let specifier_prop = phandle_array_specifier_prop(prop_name)?;
    let cells = bytes_to_u32_cells(bytes)?;

    let mut i = 0usize;
    let mut entries = Vec::new();

    while i < cells.len() {
        let phandle = cells[i];
        i += 1;

        let path = phandle_to_path.get(&phandle)?.clone();
        let target = node.fdt().get_node(&path).ok()?;

        let arg_cells = if specifier_prop.is_empty() {
            0
        } else {
            read_u32_prop(&target, specifier_prop).unwrap_or(0) as usize
        };

        if i + arg_cells > cells.len() {
            return None;
        }

        let mut entry = String::new();
        entry.push_str(&node_ref_from_path(&path, path_to_label));

        for v in &cells[i..i + arg_cells] {
            entry.push(' ');
            entry.push_str(&format!("0x{:x}", v));
        }

        i += arg_cells;
        entries.push(format!("<{}>", entry));
    }

    Some(entries.join(", "))
}

fn format_interrupts_extended(
    node: &FdtNode<'_>,
    bytes: &[u8],
    phandle_to_path: &HashMap<u32, String>,
    path_to_label: &HashMap<String, String>,
) -> Option<String> {
    let cells = bytes_to_u32_cells(bytes)?;
    let mut i = 0usize;
    let mut entries = Vec::new();

    while i < cells.len() {
        let phandle = cells[i];
        i += 1;

        let path = phandle_to_path.get(&phandle)?.clone();
        let target = node.fdt().get_node(&path).ok()?;
        let irq_cells = read_u32_prop(&target, "#interrupt-cells").unwrap_or(0) as usize;

        if i + irq_cells > cells.len() {
            return None;
        }

        let mut entry = String::new();
        entry.push_str(&node_ref_from_path(&path, path_to_label));

        for v in &cells[i..i + irq_cells] {
            entry.push(' ');
            entry.push_str(&format!("0x{:x}", v));
        }

        i += irq_cells;
        entries.push(format!("<{}>", entry));
    }

    Some(entries.join(", "))
}

fn is_internal_node_name(name: &str) -> bool {
    matches!(name, "__symbols__" | "__fixups__" | "__local_fixups__")
}

fn dump_node(
    node: &FdtNode<'_>,
    indent: usize,
    out: &mut String,
    path_to_labels: &HashMap<String, Vec<String>>,
    path_to_primary_label: &HashMap<String, String>,
    phandle_to_path: &HashMap<u32, String>,
) -> Result<(), String> {
    let path = node.path().map_err(|e| format!("node.path failed: {:?}", e))?;
    let name = node.name();
    let pad = "    ".repeat(indent);

    if is_internal_node_name(name) {
        return Ok(());
    }

    if path == "/" {
        writeln!(out, "/ {{").unwrap();
    } else if let Some(labels) = path_to_labels.get(&path) {
        writeln!(out, "{}{}: {} {{", pad, labels.join(": "), name).unwrap();
    } else {
        writeln!(out, "{}{} {{", pad, name).unwrap();
    }

    for prop in node
        .properties_iter()
        .map_err(|e| format!("properties_iter failed: {:?}", e))?
    {
        let name = prop.name();

        if name == "linux,phandle" || name == "name" {
            continue;
        }

        let bytes = prop.raw_bytes();

        if name == "phandle" {
            continue;
        }

        if name == "interrupt-parent" {
            if let Some(s) = format_phandle_array(
                node,
                name,
                bytes,
                phandle_to_path,
                path_to_primary_label,
            )
            {
                writeln!(out, "{}    {} = {};", pad, name, s).unwrap();
                continue;
            }
        }

        if name == "interrupts" {
            if let Some(s) = format_interrupts(node, bytes, phandle_to_path) {
                writeln!(out, "{}    {} = {};", pad, name, s).unwrap();
                continue;
            }
        }

        if name == "interrupts-extended" {
            if let Some(s) = format_interrupts_extended(
                node,
                bytes,
                phandle_to_path,
                path_to_primary_label,
            )
            {
                writeln!(out, "{}    {} = {};", pad, name, s).unwrap();
                continue;
            }
        }

        if let Some(strings) = decode_nul_strings(bytes) {
            let s = strings
                .into_iter()
                .map(|x| format!("\"{}\"", escape_dts_string(&x)))
                .collect::<Vec<_>>()
                .join(", ");
            writeln!(out, "{}    {} = {};", pad, name, s).unwrap();
            continue;
        }

        if name == "reg" || name == "ranges" {
            if let Some(s) = format_u32_cells(bytes) {
                writeln!(out, "{}    {} = {};", pad, name, s).unwrap();
                continue;
            }
        }

        if let Some(s) = format_phandle_array(
            node,
            name,
            bytes,
            phandle_to_path,
            path_to_primary_label,
        ) {
            writeln!(out, "{}    {} = {};", pad, name, s).unwrap();
            continue;
        }

        if let Some(nodes) = prop
            .links()
            .map_err(|e| format!("prop.links failed: {:?}", e))?
        {
            let refs: Vec<String> = nodes
                .iter()
                .map(|n| {
                    let p = n.path().map_err(|e| format!("node.path failed: {:?}", e))?;
                    Ok(node_ref_from_path(&p, path_to_primary_label))
                })
                .collect::<Result<_, String>>()?;

            writeln!(out, "{}    {} = <{}>;", pad, name, refs.join(" ")).unwrap();
            continue;
        }

        if let Some(s) = format_u32_cells(bytes) {
            writeln!(out, "{}    {} = {};", pad, name, s).unwrap();
            continue;
        }

        if bytes.is_empty() {
            writeln!(out, "{}    {};", pad, name).unwrap();
        } else {
            let hex = bytes
                .iter()
                .map(|b| format!("{:02x}", b))
                .collect::<Vec<_>>()
                .join(" ");
            writeln!(out, "{}    {} = [{}];", pad, name, hex).unwrap();
        }
    }

    for child in node
        .subnodes_iter()
        .map_err(|e| format!("subnodes_iter failed: {:?}", e))?
    {
        dump_node(
            &child,
            indent + 1,
            out,
            path_to_labels,
            path_to_primary_label,
            phandle_to_path,
        )?;
    }

    writeln!(out, "{}}};", pad).unwrap();
    Ok(())
}

pub fn dtb_to_dts(input_dtb: &[u8], output_dts_path: &str) -> Result<(), String> {
    let fdt = Fdt::new(input_dtb.to_vec().into_boxed_slice())
        .map_err(|e| format!("Fdt::new failed: {:?}", e))?;

    let root = fdt
        .get_node("/")
        .map_err(|e| format!("get_node(\"/\") failed: {:?}", e))?;

    let path_to_labels = collect_symbol_labels(&fdt)?;
    let path_to_primary_label = primary_labels(&path_to_labels);

    let mut phandle_to_path = HashMap::new();
    collect_phandles(&root, &mut phandle_to_path)?;

    let mut dts = String::new();
    dts.push_str("/dts-v1/;\n\n");
    dump_node(
        &root,
        0,
        &mut dts,
        &path_to_labels,
        &path_to_primary_label,
        &phandle_to_path,
    )?;

    let mut file = File::create(output_dts_path)
        .map_err(|e| format!("create output file failed: {e}"))?;
    file.write_all(dts.as_bytes())
        .map_err(|e| format!("write output file failed: {e}"))?;
    file.flush()
        .map_err(|e| format!("flush output file failed: {e}"))?;

    Ok(())
}

pub fn dtb_to_dts_from_path(input_dtb_path: &str, output_dts_path: &str) -> Result<(), String> {
    let dtb = std::fs::read(input_dtb_path)
        .map_err(|e| format!("read input dtb failed: {e}"))?;
    dtb_to_dts(&dtb, output_dts_path)
}

#[cfg(test)]
mod tests {
    use super::{decode_nul_strings, reorder_labels};

    #[test]
    fn decode_aligned_single_string() {
        let bytes = b"se_phys\0";
        assert_eq!(decode_nul_strings(bytes), Some(vec!["se_phys".to_string()]));
    }

    #[test]
    fn reject_empty_string_entries() {
        let bytes = b"abc\0\0";
        assert_eq!(decode_nul_strings(bytes), None);
    }

    #[test]
    fn reorder_prefers_more_descriptive_labels_first() {
        let labels = vec![
            "S8I_LEVEL".to_string(),
            "pm_v8_s8_level".to_string(),
            "VDD_CX_LEVEL".to_string(),
        ];

        assert_eq!(
            reorder_labels(&labels),
            vec![
                "VDD_CX_LEVEL".to_string(),
                "pm_v8_s8_level".to_string(),
                "S8I_LEVEL".to_string(),
            ]
        );
    }
}
