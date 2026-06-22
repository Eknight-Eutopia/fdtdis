use clap::Parser;
use std::path::PathBuf;
use std::fs;

pub mod export;

#[derive(Parser)]
#[command(version, about, long_about = None)]
struct Cli {
    #[arg(short = 'o', long = "output")]
    output: PathBuf,

    #[arg(short = 'i', long = "input")]
    input: PathBuf,
}


fn main() {
    let cli = Cli::parse();

    let fdt_bin = fs::read(&cli.input).unwrap();
    export::dtb_to_dts(&fdt_bin, &cli.output.to_str().unwrap()).unwrap();
}
