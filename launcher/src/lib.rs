//! Biblioteca principal do `medarot-launcher`: extração de `.3ds`, descompressão BLZ,
//! configuração `config.toml`, integração com `3dsrecomp` e inicialização do `medarot-host`.

pub mod blz;
pub mod config;
pub mod extracao;
pub mod host;
pub mod lobby;
pub mod recomp;
pub mod zip_rom;
