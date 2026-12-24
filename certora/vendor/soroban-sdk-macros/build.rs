fn main() {
    println!("cargo:rerun-if-env-changed=CERTORA_EXACT_UNPACK");
    println!("cargo:rerun-if-env-changed=CERTORA_CONVERSION_HOOKS");
}
