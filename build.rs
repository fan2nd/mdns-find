use std::{path::Path, process::Command};

fn pnpm(args: &[&str]) {
    let command = if cfg!(windows) { "pnpm.cmd" } else { "pnpm" };
    let result = Command::new(command)
        .args(args)
        .current_dir("web")
        .status()
        .expect("构建 MdnsFind 管理页需要 Node.js 和 pnpm");
    assert!(result.success(), "pnpm {} 失败", args.join(" "));
}

fn main() {
    for input in [
        "src",
        "index.html",
        "package.json",
        "pnpm-lock.yaml",
        "pnpm-workspace.yaml",
        "vite.config.ts",
        "tsconfig.json",
    ] {
        println!("cargo:rerun-if-changed=web/{input}");
    }
    if !Path::new("web/node_modules/.bin/vite").exists() {
        pnpm(&["install", "--frozen-lockfile"]);
    }
    pnpm(&["run", "build"]);
}
