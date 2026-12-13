use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use anyhow::{Result, Error, anyhow, bail};
use serde::Deserialize;

use crate::component::{
    Component, ComponentHandle, ComponentHandleCommand, ComponentParams, HandlerStatus,
    MessageDispatcher,
};
use crate::ports::{BoolMessage, BytesMessage, I2cMessage, I2cRequestOp, I2cResponse, I2cResponseOp, I2cTransaction, SystemPort};

pub mod bridge;
pub mod error;
pub mod header;
pub mod status;

pub use bridge::{Bridge, BridgeError, I2cSpeed, UartParity, UartStopBits};
pub use header::{GpioChannel, I2cChannel, UartChannel};
pub use status::Status;

// Config

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct I2cConfig {
    speed: String, // "slow" | "fast"
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct UartConfig {
    baudrate: u32,  // b/s
    stopbits: u8,   // "1" | "2"
    parity: String, // "none" | "even" | "odd"
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HilConfig {
    #[serde(default)]
    i2c: HashMap<String, I2cConfig>,
    #[serde(default)]
    uart: HashMap<String, UartConfig>,
}

// State

struct HilState {}

// Component

struct GpioPort {
    channel: GpioChannel,
    port: SystemPort<BoolMessage>
}
struct I2cPort  {
    channel: I2cChannel,
    speed: I2cSpeed,
    port: SystemPort<I2cMessage>
}
struct UartPort {
    channel: UartChannel,
    baudrate: u32,
    stop_bits: UartStopBits,
    parity: UartParity,
    port: SystemPort<BytesMessage>,
}

#[derive(Default)]
pub struct HilComponent {
    gpio: Vec<GpioPort>,
    i2c: Vec<I2cPort>,
    uart: Vec<UartPort>,
}

impl Component for HilComponent {
    fn start(self: Box<Self>, _sim_start_time: Instant) -> Result<ComponentHandle> {

        // Connect and configure before spawning: a missing board fails startup immediately
        let bridge = Arc::new(Bridge::open()?);

        // Apply given I2Cs and UARTs configuration for the whole session
        for i in &self.i2c {
            bridge.i2c_set_speed(i.channel, i.speed)?;
        }
        for u in &self.uart {
            bridge.uart_set_baudrate(u.channel, u.baudrate)?;
            bridge.uart_set_stop_bits(u.channel, u.stop_bits)?;
            bridge.uart_set_parity(u.channel, u.parity)?;
        }

        // Build component handle
        let handle = ComponentHandle::start(move |command_receiver, event_sender, logger, _status| {
            let logger = &logger;
            let rt = Arc::new(
                tokio::runtime::Builder::new_current_thread().enable_time().build()?,
            );
            let mut dispatcher = MessageDispatcher::<HilState>::new();

            // Basic commands
            dispatcher.register(command_receiver, Box::new(|msg, _state| {
                match msg {
                    ComponentHandleCommand::Stop => {
                        logger.info("Stopping HIL component")?;
                        return Ok(HandlerStatus::Stop);
                    }
                    ComponentHandleCommand::StartStatusUpdates => {}
                    ComponentHandleCommand::StopStatusUpdates => {}
                    ComponentHandleCommand::SimulatorCommand { command, .. } => {
                        logger.error(format!("HIL does not support simulator command: {command}"))?;
                    }
                }
                Ok(HandlerStatus::Ok)
            }));

            // Register error listener
            let error_logger = logger.clone();
            bridge.bridge_set_error_listener(move |error| {
                let _ = error_logger.error(error.traceback());
            });

            // Register GPIO events
            for g in &self.gpio {
                
                // Asynchronous downstream (sim -> bridge)
                let (bridge_tx, channel) = (bridge.clone(), g.channel);
                dispatcher.register_system_port(&g.port, Box::new(move |msg, _state| {
                    if msg { bridge_tx.gpio_set(channel)? } else { bridge_tx.gpio_reset(channel)? }
                    Ok(HandlerStatus::Ok)
                }));

                // Reset GPIO state on sim side to match bridge reset state
                g.port.send(false);

                // Asynchronous upstream (bridge -> sim)
                let out = g.port.clone();
                bridge.gpio_set_state_listener(channel, move |state| {
                    out.send(state);
                })?;
            }

            // Register UART events
            for u in &self.uart {

                // Asynchronous downstream (sim -> bridge)
                let (bridge_tx, channel) = (bridge.clone(), u.channel);
                dispatcher.register_system_port(&u.port, Box::new(move |msg: BytesMessage, _state| {
                    bridge_tx.uart_transmit(channel, &msg)?;
                    Ok(HandlerStatus::Ok)
                }));

                // Asynchronous upstream (bridge -> sim)
                let out = u.port.clone();
                bridge.uart_set_receive_listener(channel, move |data| {
                    out.send(data.to_vec());
                })?;
            }

            // Register I2C events
            for i in &self.i2c {

                // Asynchronous downstream + synchronous upstream (sim -> bridge -> sim)
                let (bridge, rt, channel) = (bridge.clone(), rt.clone(), i.channel);
                let reply_port = i.port.clone();
                dispatcher.register_system_port(&i.port, Box::new(move |msg: I2cMessage, _state| {
                    match rt.block_on(i2c_transaction(&bridge, channel, &msg)) {
                        Ok(response) => reply_port.send(I2cTransaction::Response(I2cResponse { op: response })),
                        Err(e) => logger.error(format!("I2C {channel:?}: {e}"))?,
                    }
                    Ok(HandlerStatus::Ok)
                }));
            }

            // Run components until stopped or if an error occurs
            dispatcher.start_dispatch(HilState {})?;

            // Cleanup listeners on bridge side
            for g in &self.gpio {
                bridge.gpio_clear_state_listener(g.channel);
            }
            for u in &self.uart {
                bridge.uart_clear_receive_listener(u.channel);
            }
            let _ = event_sender;
            Ok(())
        });

        Ok(handle)
    }

    fn from_params(mut params: ComponentParams) -> Result<Self>
    where
        Self: Sized,
    {
        // Read configuration from YAML
        let mut comp = Self::default();
        let config = serde_json::from_value::<HilConfig>(params.config().clone())?;

        // For each declared system port
        let names: Vec<String> = params.system_ports.keys().cloned().collect();
        for name in names {
            let port = params.system_ports.remove(&name).unwrap();

            // GPIOs
            if let Some(channel) = parse_gpio(&name) {
                comp.gpio.push(GpioPort { channel, port: port.into_bool()? });
            }
            
            // I2Cs
            else if let Some(channel) = parse_i2c(&name) {
                let key = i2c_key(channel);
                let cfg = config.i2c.get(key)
                    .ok_or_else(|| anyhow!("Missing i2c config '{key}' for port '{name}'"))?;

                // Parse speed setting
                let speed = match cfg.speed.to_lowercase().as_str() {
                    "slow" => I2cSpeed::Slow,
                    "fast" => I2cSpeed::Fast,
                    s => bail!("Invalid I2C speed '{s}' for '{key}' (expected slow or fast)"),
                };
                comp.i2c.push(I2cPort { channel, speed, port: port.into_i2c()? });
            }
            
            // UARTs
            else if let Some(channel) = parse_uart(&name) {
                let key = uart_key(channel);
                let cfg = config.uart.get(key)
                    .ok_or_else(|| anyhow!("Missing uart config '{key}' for port '{name}'"))?;

                // Parse stop bits setting
                let stop_bits = match cfg.stopbits {
                    1 => UartStopBits::One,
                    2 => UartStopBits::Two,
                    s => bail!("Invalid UART stopbits '{s}' for '{key}' (expected 1 or 2)"),
                };

                // Parse parity setting
                let parity = match cfg.parity.to_lowercase().as_str() {
                    "none" => UartParity::No,
                    "even" => UartParity::Even,
                    "odd" => UartParity::Odd,
                    s => bail!("Invalid UART parity '{s}' for '{key}' (expected none, even or odd)"),
                };
                comp.uart.push(UartPort {
                    channel, baudrate: cfg.baudrate, stop_bits, parity, port: port.into_bytes()?,
                });
            } else {
                bail!("Unknown system port '{name}' for HilComponent");
            }
        }

        // Config entries without a matching port are almost certainly typos
        for key in config.i2c.keys() {
            if !comp.i2c.iter().any(|p| i2c_key(p.channel) == key) {
                bail!("i2c config '{key}' does not match any declared i2c port");
            }
        }
        for key in config.uart.keys() {
            if !comp.uart.iter().any(|p| uart_key(p.channel) == key) {
                bail!("uart config '{key}' does not match any declared uart port");
            }
        }

        Ok(comp)
    }
}

async fn i2c_transaction(bridge: &Bridge, ch: I2cChannel, transaction: &I2cTransaction) -> Result<I2cResponseOp> {

    // Expect request (sim is master, act as slave)
    let request = match transaction {
        I2cTransaction::Request(request) => request,
        I2cTransaction::Response(_) => return Err(Error::msg("HIL Error : Expected 'I2cTransaction::Request', found 'I2cTransaction::Response'")),
    };

    // Match transaction type
    Ok(match &request.op {
        I2cRequestOp::Write(data) => {
            bridge.i2c_write(ch, request.addr as u8, &data)?;
            I2cResponseOp::Write
        },
        I2cRequestOp::Read(len) => {
            let response = bridge.i2c_read(ch, request.addr as u8, *len as u16).await?;
            I2cResponseOp::Read(response)
        },
    })
}

// System ports names

fn parse_gpio(s: &str) -> Option<GpioChannel> {
    use GpioChannel::*;
    Some(match s {
        "gpoAdcsBoot" => AdcsBoot, "gpoEpsHbA" => EpsHbA, "gpoEpsHbB" => EpsHbB,
        "gpoGnssEnable" => GnssEnable, "gpiGnssPwrOc" => GnssPwrOc,
        "gpiSpadCdone" => SpadCdone, "gpiSpadPgood" => SpadPgood,
        "gpoSpadReset" => SpadReset, "gpoSpadBkpcfg" => SpadBkpcfg,
        _ => return None,
    })
}

fn parse_i2c(s: &str) -> Option<I2cChannel> {
    Some(match s { "i2cMain" => I2cChannel::Main, "i2cEps" => I2cChannel::Eps, _ => return None })
}

fn parse_uart(s: &str) -> Option<UartChannel> {
    use UartChannel::*;
    Some(match s {
        "uartAdcs" => Adcs, "uartUhfA" => UhfA, "uartUhfB" => UhfB, "uartGnssA" => GnssA,
        "uartGnssB" => GnssB, "rs422Adcs" => AdcsRs422, "rs422Spad" => SpadRs422,
        _ => return None,
    })
}

// Configuration keys

fn i2c_key(ch: I2cChannel) -> &'static str {
    match ch {
        I2cChannel::Main => "main",
        I2cChannel::Eps => "eps",
    }
}

fn uart_key(ch: UartChannel) -> &'static str {
    use UartChannel::*;
    match ch {
        Adcs => "adcs", UhfA => "uhf_a", UhfB => "uhf_b",
        GnssA => "gnss_a", GnssB => "gnss_b",
        AdcsRs422 => "adcs_rs422", SpadRs422 => "spad_rs422",
    }
}
