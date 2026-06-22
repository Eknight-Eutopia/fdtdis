# Fdtdis

A small DTB to DTS exporter built on top of `libfdt-rs`.

## What it does

- parse a `.dtb` file directly in Rust
- export a readable `.dts`
- recover many phandle-based properties to `&label` form
- restore node labels from `__symbols__`

The current implementation does not shell out to `dtc` or `fdtget` during
conversion. It reads the DTB through `libfdt-rs` and formats the tree manually.

## How it works

The exporter currently does the following:

1. load the DTB with `libfdt-rs`
2. walk the tree and collect `phandle` / `linux,phandle`
3. read `__symbols__` and build `path -> labels`
4. resolve known phandle-array properties and print `&label` instead of raw
   phandle cells
5. format remaining properties as:
   - NUL-separated strings
   - `<...>` cell lists
   - raw byte arrays `[xx xx ...]`

There is dedicated handling for common Linux device tree phandle properties,
including:

- `clocks`
- `resets`
- `power-domains`
- `iommus`
- `interconnects`
- `mboxes`
- `phys`
- `gpios` / `*-gpio` / `*-gpios`
- `interrupts-extended`
- `pinctrl-*`
- `*-supply`

## Usage

```bash
cargo run -- -i input.dtb -o output.dts
```

CLI help:

```text
Usage: fdtdis --output <OUTPUT> --input <INPUT>

Options:
  -o, --output <OUTPUT>
  -i, --input <INPUT>
  -h, --help
  -V, --version
```

## Current status

The implementation in [src/export.rs](/mnt/Data/Android/Tools/fdtdis/src/export.rs)
already fixes two important classes of problems:

- 4-byte aligned string properties such as `reg-names = "se_phys"` are no
  longer emitted as raw cells
- nodes that have multiple labels in `__symbols__` no longer lose those labels
  during export

## Known limitations

When comparing generated output against `xiaomi.dts`, the main remaining
difference is label preference, not basic phandle recovery.

One DT node path can have multiple valid labels in `__symbols__`. The DTB does
not tell us which one should be treated as the canonical printed name for every
reference site. Because of that:

- exported node definitions may contain multiple labels, for example
  `a: b: node { ... }`
- a generated reference may use a different but still valid label than the one
  chosen in `xiaomi.dts`

So the remaining work is mostly about improving label-selection heuristics.

## Validation

Useful local checks:

```bash
cargo test
cargo run -- -i xiaomi.dtb -o /tmp/current-out.dts
```

