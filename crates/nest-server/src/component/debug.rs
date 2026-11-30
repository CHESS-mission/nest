use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use anyhow::{Result, anyhow, bail};

use crate::component::{
    Component, ComponentHandle, ComponentHandleCommand, ComponentParams, HandlerStatus,
    MessageDispatcher,
};
use crate::ports::{BoolMessage, BytesMessage, I2cMessage, I2cRequest, I2cRequestOp, I2cResponseOp, I2cTransaction, SystemPort};

// State

#[derive(Default)]
struct DebugState {
    /// Last known value per GPIO (written by us or received from the wire)
    gpio: HashMap<String, bool>,
}

// Component

/// Ports keyed by short name ("gnss_enable", "main", "uhf_a", ...)
#[derive(Default)]
struct Ports {
    gpio: HashMap<String, SystemPort<BoolMessage>>,
    i2c: HashMap<String, SystemPort<I2cMessage>>,
    uart: HashMap<String, SystemPort<BytesMessage>>,
}

#[derive(Default)]
pub struct DebugComponent {
    ports: Ports,
}

impl Component for DebugComponent {
    fn start(self: Box<Self>, _sim_start_time: Instant) -> Result<ComponentHandle> {
        let ports = Arc::new(self.ports);

        let handle = ComponentHandle::start(move |command_receiver, event_sender, logger, _status| {
            let logger = &logger;
            let mut dispatcher = MessageDispatcher::<DebugState>::new();

            // Commands: Stop is handled, SimulatorCommand is parsed as a text line
            {
                let ports = ports.clone();
                dispatcher.register(command_receiver, Box::new(move |msg, state| {
                    match msg {
                        ComponentHandleCommand::Stop => {
                            logger.info("Stopping debug component")?;
                            return Ok(HandlerStatus::Stop);
                        }
                        ComponentHandleCommand::StartStatusUpdates => {}
                        ComponentHandleCommand::StopStatusUpdates => {}
                        ComponentHandleCommand::SimulatorCommand { command, .. } => {
                            // Bad input must never stop the simulation
                            match execute(&command.to_string(), &ports, state) {
                                Ok(out) => logger.info(out)?,
                                Err(e) => logger.error(format!("debug: {e}"))?,
                            }
                        }
                    }
                    Ok(HandlerStatus::Ok)
                }));
            }

            // Incoming GPIO values: remember and log
            for (name, port) in &ports.gpio {
                let name = name.clone();
                dispatcher.register_system_port(port, Box::new(move |msg: BoolMessage, state| {
                    state.gpio.insert(name.clone(), msg);
                    logger.info(format!("gpio {name} <- {}", u8::from(msg)))?;
                    Ok(HandlerStatus::Ok)
                }));
            }

            // Incoming I2C responses: log
            for (name, port) in &ports.i2c {
                let name = name.clone();
                dispatcher.register_system_port(port, Box::new(move |msg: I2cMessage, _state| {
                    match msg {
                        I2cTransaction::Response(resp) => match resp.op {
                            I2cResponseOp::Write => logger.info(format!("i2c {name} <- write done"))?,
                            I2cResponseOp::Read(data) => {
                                logger.info(format!("i2c {name} <- {}", describe(&data)))?
                            }
                        },
                        // Requests only travel debug -> HIL, so receiving one means a wiring mistake
                        I2cTransaction::Request(_) => {
                            logger.error(format!("i2c {name}: received a request, expected a response"))?
                        }
                    }
                    Ok(HandlerStatus::Ok)
                }));
            }

            // Incoming UART data: log
            for (name, port) in &ports.uart {
                let name = name.clone();
                dispatcher.register_system_port(port, Box::new(move |msg: BytesMessage, _state| {
                    logger.info(format!("uart {name} <- {}", describe(&msg)))?;
                    Ok(HandlerStatus::Ok)
                }));
            }

            dispatcher.start_dispatch(DebugState::default())?;
            let _ = event_sender;
            Ok(())
        });

        Ok(handle)
    }

    fn from_params(mut params: ComponentParams) -> Result<Self>
    where
        Self: Sized,
    {
        let mut comp = Self::default();

        let names: Vec<String> = params.system_ports.keys().cloned().collect();
        for name in names {
            let port = params.system_ports.remove(&name).unwrap();

            if let Some(ch) = name.strip_prefix("gpio") {
                comp.ports.gpio.insert(ch.to_string(), port.into_bool()?);
            } else if let Some(ch) = name.strip_prefix("i2c") {
                comp.ports.i2c.insert(ch.to_string(), port.into_i2c()?);
            } else if let Some(ch) = name.strip_prefix("uart") {
                comp.ports.uart.insert(ch.to_string(), port.into_bytes()?);
            } else {
                bail!("Unknown system port {name} for DebugComponent (expected gpio*, i2c*, uart*)");
            }
        }
        Ok(comp)
    }
}

// Commands

const HELP: &str = "\
debug commands:
  list
  gpio set|reset|get <name>
  i2c write <name> <addr> <hex...>
  i2c read <name> <addr> <len>
  uart send <name> <hex...>
  uart text <name> <text>   (escapes: \\r \\n \\t \\\\)";

fn execute(line: &str, ports: &Ports, state: &mut DebugState) -> Result<String> {
    let t: Vec<&str> = line.split_whitespace().collect();

    match t.as_slice() {
        ["help"] => Ok(HELP.to_string()),

        ["list"] => Ok(format!(
            "gpio: {:?}\ni2c: {:?}\nuart: {:?}",
            sorted_keys(&ports.gpio), sorted_keys(&ports.i2c), sorted_keys(&ports.uart)
        )),

        // GPIO
        ["gpio", action @ ("set" | "reset"), name] => {
            let value = *action == "set";
            lookup(&ports.gpio, "gpio", name)?.send(value); // ASSUMPTION: send(bool), returns ()
            state.gpio.insert(name.to_string(), value);
            Ok(format!("gpio {name} -> {}", u8::from(value)))
        }
        ["gpio", "get", name] => {
            lookup(&ports.gpio, "gpio", name)?; // validate the name
            Ok(match state.gpio.get(*name) {
                Some(v) => format!("gpio {name} = {} (last known value)", u8::from(*v)),
                None => format!("gpio {name} = unknown (nothing written or received yet)"),
            })
        }

        // I2C
        ["i2c", "write", name, addr, data @ ..] => {
            let data = parse_hex(data)?;
            if data.is_empty() { bail!("i2c write needs at least one data byte"); }
            i2c_send(ports, name, parse_num(addr, 0xFF)? as u16, I2cRequestOp::Write(data))
        }
        ["i2c", "read", name, addr, len] => {
            let len = parse_num(len, 0xFFFF)?;
            if len == 0 { bail!("i2c read length must be at least 1"); }
            i2c_send(ports, name, parse_num(addr, 0xFF)? as u16, I2cRequestOp::Read(len as u32))
        }

        // UART
        ["uart", "send", name, data @ ..] => {
            let data = parse_hex(data)?;
            uart_send(ports, name, data)
        }
        ["uart", "text", name, ..] => {
            let text = unescape(remainder(line, 3));
            if text.is_empty() { bail!("uart text needs some text"); }
            uart_send(ports, name, text.into_bytes())
        }

        _ => bail!("unknown or malformed command '{}'. Try 'help'.", line.trim()),
    }
}

fn i2c_send(ports: &Ports, name: &str, addr: u16, op: I2cRequestOp) -> Result<String> {
    let port = lookup(&ports.i2c, "i2c", name)?;
    let shown = match &op {
        I2cRequestOp::Write(data) => format!("write {}", describe(data)),
        I2cRequestOp::Read(len) => format!("read {len} B"),
    };
    port.send(I2cTransaction::Request(I2cRequest { addr, op }));
    Ok(format!("i2c {name} -> 0x{addr:02X} {shown}"))
}

fn uart_send(ports: &Ports, name: &str, data: Vec<u8>) -> Result<String> {
    let port = lookup(&ports.uart, "uart", name)?;
    let shown = describe(&data);
    port.send(data);
    Ok(format!("uart {name} -> {shown}"))
}

// Helpers

fn lookup<'a, T>(map: &'a HashMap<String, T>, kind: &str, name: &str) -> Result<&'a T> {
    map.get(name).ok_or_else(|| {
        anyhow!("no {kind} port '{name}' on this component (have: {:?})", sorted_keys(map))
    })
}

fn sorted_keys<T>(map: &HashMap<String, T>) -> Vec<&str> {
    let mut keys: Vec<&str> = map.keys().map(String::as_str).collect();
    keys.sort_unstable();
    keys
}

fn parse_num(s: &str, max: u32) -> Result<u32> {
    let parsed = match s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        Some(hex) => u32::from_str_radix(hex, 16),
        None => s.parse::<u32>(),
    };
    parsed
        .ok()
        .filter(|n| *n <= max)
        .ok_or_else(|| anyhow!("'{s}' is not a number in 0..={max}"))
}

/// Tokens such as "DE", "0xAD", "beef" -> bytes
fn parse_hex(tokens: &[&str]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    for token in tokens {
        let t = token.trim_start_matches("0x").trim_start_matches("0X");
        if t.is_empty() || t.len() % 2 != 0 || !t.is_ascii() {
            bail!("bad hex '{token}' (whole bytes only, e.g. 0A 1F or 0a1f)");
        }
        for i in (0..t.len()).step_by(2) {
            out.push(u8::from_str_radix(&t[i..i + 2], 16)
                .map_err(|_| anyhow!("bad hex byte '{}' in '{token}'", &t[i..i + 2]))?);
        }
    }
    Ok(out)
}

/// The rest of the line after `words` whitespace-separated words
fn remainder(line: &str, words: usize) -> &str {
    let mut s = line.trim_start();
    for _ in 0..words {
        s = s.trim_start_matches(|c: char| !c.is_whitespace()).trim_start();
    }
    s
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' { out.push(c); continue; }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('\\') => out.push('\\'),
            Some(other) => { out.push('\\'); out.push(other); }
            None => out.push('\\'),
        }
    }
    out
}

fn describe(data: &[u8]) -> String {
    let hex: Vec<String> = data.iter().map(|b| format!("{b:02X}")).collect();
    let ascii: String = data.iter()
        .map(|&b| if (0x20..0x7F).contains(&b) { b as char } else { '.' })
        .collect();
    format!("{} ({} B)  |{ascii}|", hex.join(" "), data.len())
}
