use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use anyhow::{Result, anyhow, bail};

use crate::component::{
    Component, ComponentHandle, ComponentHandleCommand, ComponentParams, HandlerStatus,
    MessageDispatcher,
};
use crate::ports::{BoolMessage, BytesMessage, SystemPort}; // ASSUMPTION: same as the HIL component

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
    i2c: HashMap<String, SystemPort<BytesMessage>>,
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

            // Incoming I2C replies and UART data: log
            for (kind, group) in [("i2c", &ports.i2c), ("uart", &ports.uart)] {
                for (name, port) in group {
                    let name = name.clone();
                    dispatcher.register_system_port(port, Box::new(move |msg: BytesMessage, _state| {
                        logger.info(format!("{kind} {name} <- {}", describe(&msg)))?;
                        Ok(HandlerStatus::Ok)
                    }));
                }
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

            if let Some(ch) = name.strip_prefix("gpio_") {
                comp.ports.gpio.insert(ch.to_string(), port.into_bool()?);
            } else if let Some(ch) = name.strip_prefix("i2c_") {
                comp.ports.i2c.insert(ch.to_string(), port.into_bytes()?); // ASSUMPTION: into_bytes()
            } else if let Some(ch) = name.strip_prefix("uart_") {
                comp.ports.uart.insert(ch.to_string(), port.into_bytes()?);
            } else {
                bail!("Unknown system port {name} for DebugComponent (expected gpio_*, i2c_* or uart_*)");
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
  i2c wr <name> <addr> <len> <hex...>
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

        // I2C, wire format of the HIL component: [addr, read_len, data...]
        ["i2c", "write", name, addr, data @ ..] => {
            let data = parse_hex(data)?;
            if data.is_empty() { bail!("i2c write needs at least one data byte"); }
            i2c_send(ports, name, parse_u8(addr)?, 0, &data)
        }
        ["i2c", "read", name, addr, len] => i2c_send(ports, name, parse_u8(addr)?, parse_u8(len)?, &[]),
        ["i2c", "wr", name, addr, len, data @ ..] => {
            let data = parse_hex(data)?;
            if data.is_empty() { bail!("i2c wr needs at least one data byte"); }
            i2c_send(ports, name, parse_u8(addr)?, parse_u8(len)?, &data)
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

fn i2c_send(ports: &Ports, name: &str, addr: u8, read_len: u8, data: &[u8]) -> Result<String> {
    let port = lookup(&ports.i2c, "i2c", name)?;
    let mut msg = vec![addr, read_len];
    msg.extend_from_slice(data);
    let shown = describe(&msg);
    port.send(msg); // ASSUMPTION: BytesMessage built from Vec<u8>
    Ok(format!("i2c {name} -> {shown}"))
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

/// "0x48" or "72"
fn parse_u8(s: &str) -> Result<u8> {
    let parsed = match s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        Some(hex) => u8::from_str_radix(hex, 16),
        None => s.parse::<u8>(),
    };
    parsed.map_err(|_| anyhow!("'{s}' is not a byte (0..255, or 0x00..0xFF)"))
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

/// "48 65 6C 6C 6F  |Hello|"
fn describe(data: &[u8]) -> String {
    let hex: Vec<String> = data.iter().map(|b| format!("{b:02X}")).collect();
    let ascii: String = data.iter()
        .map(|&b| if (0x20..0x7F).contains(&b) { b as char } else { '.' })
        .collect();
    format!("{} ({} B)  |{ascii}|", hex.join(" "), data.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_parsing() {
        assert_eq!(parse_hex(&["DE", "0xAD", "beef"]).unwrap(), [0xDE, 0xAD, 0xBE, 0xEF]);
        assert!(parse_hex(&["5"]).is_err());
        assert!(parse_hex(&["zz"]).is_err());
    }

    #[test]
    fn numbers() {
        assert_eq!(parse_u8("0x48").unwrap(), 0x48);
        assert_eq!(parse_u8("72").unwrap(), 72);
        assert!(parse_u8("256").is_err());
    }

    #[test]
    fn text_remainder_and_escapes() {
        assert_eq!(remainder("uart text uhf_a AT+GO\\r\\n", 3), "AT+GO\\r\\n");
        assert_eq!(unescape("AT\\r\\n"), "AT\r\n");
    }
}
