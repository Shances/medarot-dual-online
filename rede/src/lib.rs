//! Crate sala-medarot: Servidor autônomo e utilitários de sala de rede para Medarot Dual (3DS).

pub mod room;

pub use room::{
    list_rooms, Connection, Link, Mac, Member, RoomInfo, Server, BROADCAST, DEFAULT_PORT, LARGEST, MAX_ROOMS,
    MAX_ROOM_NAME, PATIENCE, VERSION,
};
