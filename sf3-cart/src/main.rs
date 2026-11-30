fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let input = std::io::BufReader::new(std::io::stdin());
    std::process::exit(sf3_cart::run(&args, input, std::io::stdout()));
}
