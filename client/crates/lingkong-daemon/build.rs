use std::{env, fs, path::Path};

fn main() {
    // Only embed the HTML entry point and files actually referenced by
    // Vite's production entry point. Never serve arbitrary host files.
    let dir = Path::new("../../dist-web");
    let html = dir.join("web.html");
    println!("cargo:rerun-if-changed=../../dist-web");
    let mut arms = String::new();
    if html.is_file() {
        assert!(!dir.is_symlink() && !html.is_symlink());
        let entry = fs::read_to_string(&html).unwrap();
        arms += &format!(
            "\"/\" | \"/web.html\" => Some((\"text/html; charset=utf-8\", include_bytes!({:?}))),\n",
            html.canonicalize().unwrap()
        );
        let assets = dir.join("assets");
        assert!(!assets.is_symlink());
        for asset in assets.read_dir().unwrap() {
            let file = asset.unwrap();
            let path = file.path();
            let name = file.file_name().into_string().unwrap();
            if !file.file_type().unwrap().is_file()
                || !name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
                || !(entry.contains(&format!("\"/assets/{name}\""))
                    || entry.contains(&format!("\"./assets/{name}\"")))
            {
                continue;
            }
            let mime = match path.extension().and_then(|s| s.to_str()) {
                Some("js") => "text/javascript; charset=utf-8",
                Some("css") => "text/css; charset=utf-8",
                _ => continue,
            };
            arms += &format!(
                "\"/assets/{name}\" => Some(({mime:?}, include_bytes!({:?}))),\n",
                path.canonicalize().unwrap()
            );
        }
        assert!(
            arms.contains("text/javascript"),
            "missing Web GUI assets, run pnpm run build:web"
        );
    } else {
        println!(
            "cargo:warning=Web GUI missing. Run pnpm run build:web before building lingkongd."
        );
    }
    fs::write(Path::new(&env::var_os("OUT_DIR").unwrap()).join("web.rs"),
        format!("fn asset(path:&str) -> Option<(&'static str, &'static [u8])> {{match path {{ {arms} _=>None }} }}")).unwrap();
}
