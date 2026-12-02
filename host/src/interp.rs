//! interpretador de reserva: o `zakuro-cpu` (MIT, em vendor/) executa as instruções que o recompilador não alcançou.
//! Dois usos: (1) `interpret` da ABI, quando o código gerado pede uma instrução; (2) `run_slice`, quando
//! o endereço de r15 não tem função recompilada (entrada no meio de uma função, por exemplo 0x00410014).
//! Modelo: ref/zakuro/recompiled.rs (`interpret`, `load`, `store`).

use recomp_abi::Context;
use zakuro_cpu::{Bus, Cpu, Exit};

use crate::memory::Memory;

pub struct MemBus<'a>(pub &'a mut Memory);

impl Bus for MemBus<'_> {
    fn read8(&mut self, addr: u32) -> u8 {
        self.0.read8(addr)
    }
    fn read16(&mut self, addr: u32) -> u16 {
        self.0.read16(addr)
    }
    fn read32(&mut self, addr: u32) -> u32 {
        self.0.read32(addr)
    }
    fn write8(&mut self, addr: u32, value: u8) {
        self.0.write8(addr, value)
    }
    fn write16(&mut self, addr: u32, value: u16) {
        self.0.write16(addr, value)
    }
    fn write32(&mut self, addr: u32, value: u32) {
        self.0.write32(addr, value)
    }
}

/// registradores, flags, modo, VFP e TLS do Context para a CPU interpretada
///
/// # Safety
/// ctx.vfp e ctx.fpscr apontam para 32 palavras e uma palavra válidas (a ABI garante)
pub unsafe fn load(ctx: &Context, cpu: &mut Cpu) {
    cpu.regs = ctx.r;
    cpu.cpsr.n = ctx.n != 0;
    cpu.cpsr.z = ctx.z != 0;
    cpu.cpsr.c = ctx.c != 0;
    cpu.cpsr.v = ctx.v != 0;
    cpu.cpsr.q = ctx.q != 0;
    cpu.cpsr.ge = ctx.ge;
    cpu.cpsr.thumb = ctx.thumb != 0;
    cpu.exclusive_addr = (ctx.exclusive != 0).then_some(ctx.exclusive_address);
    cpu.cp15.thread_id_ro = ctx.tls;
    unsafe {
        for i in 0..32 {
            cpu.vfp.regs[i] = *ctx.vfp.add(i);
        }
        cpu.vfp.fpscr = *ctx.fpscr;
    }
}

/// o contrário de `load`
///
/// # Safety
/// as mesmas de `load`
pub unsafe fn store(cpu: &Cpu, ctx: &mut Context) {
    ctx.r = cpu.regs;
    ctx.n = cpu.cpsr.n as u8;
    ctx.z = cpu.cpsr.z as u8;
    ctx.c = cpu.cpsr.c as u8;
    ctx.v = cpu.cpsr.v as u8;
    ctx.q = cpu.cpsr.q as u8;
    ctx.ge = cpu.cpsr.ge;
    ctx.thumb = cpu.cpsr.thumb as u8;
    ctx.exclusive = cpu.exclusive_addr.is_some() as u8;
    ctx.exclusive_address = cpu.exclusive_addr.unwrap_or(0);
    unsafe {
        for i in 0..32 {
            *ctx.vfp.add(i) = cpu.vfp.regs[i];
        }
        *ctx.fpscr = cpu.vfp.fpscr;
    }
}

/// interpreta UMA instrução em `address` (sem o bit Thumb; o modo vem de ctx.thumb); devolve o motivo de parada, se houve
///
/// # Safety
/// ctx é o Context vivo da fatia, como em `load`
pub unsafe fn step_one(cpu: &mut Cpu, mem: &mut Memory, ctx: &mut Context, address: u32) -> Option<Exit> {
    unsafe { load(ctx, cpu) };
    cpu.regs[15] = address;
    let exit = cpu.step(&mut MemBus(mem));
    unsafe { store(cpu, ctx) };
    exit
}
