fn main() {
    match cc::Build::new().try_get_compiler() {
        Ok(t) => {
            println!("cc_path={}", t.path().display());
            let cmd = t.to_command();
            println!("program={:?} args={:?}", cmd.get_program(), cmd.get_args().collect::<Vec<_>>());
            let envs: Vec<(String, String)> = cmd.get_envs().filter_map(|(k, v)| Some((k.to_string_lossy().into_owned(), v?.to_string_lossy().into_owned()))).collect();
            for (k, v) in envs { if k.eq_ignore_ascii_case("INCLUDE") || k.eq_ignore_ascii_case("LIB") || k.eq_ignore_ascii_case("PATH") { println!("env {k}={v}"); } }
        }
        Err(e) => println!("ERROR: {e}"),
    }
}
