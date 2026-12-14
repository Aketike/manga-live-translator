`rust-core/Cargo.toml` icine ekle (yoksa):

```toml
[lib]
crate-type = ["cdylib", "lib"]

[dependencies]
uniffi = { version = "0.28", features = ["cli"] }

[[bin]]
name = "uniffi-bindgen"
path = "src/bin/uniffi-bindgen.rs"
```

`lib.rs` basinda proc-macro modunu ac: `uniffi::setup_scaffolding!();`
Disa acilan tipler/fonksiyonlar: `#[uniffi::export]`, `#[derive(uniffi::Record)]`, `#[derive(uniffi::Object)]`.
Not: `.so` adi crate adindan gelir (`lib<crate_adi>.so`); workflow'daki `CRATE_LIB` degiskenini buna gore ayarla.
