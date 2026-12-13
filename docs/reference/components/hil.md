---
title: Hardware-in-the-loop
---

# Hardware-in-the-loop Component

A NEST component which provide direct access to most hardware ports available on the PC104 bus of the **CHESS Pathfinder-0** mission using the **NEST-HW-Bridge** board. More details about the hardware and the firmware are available at [https://gitlab.com/pathfinder-0/semester-projects/nest-hardware-in-the-loop](https://gitlab.com/pathfinder-0/semester-projects/nest-hardware-in-the-loop). In the aforementioned repo, an example scenario is provided with a Powershell script which use `usbipd` to forward USB to WSL in case the host machine runs on Windows. Also, if the NEST server is running with docker, don't forget to add the following arguments to your `docker run` command :
```bash
-v /dev:/dev --device-cgroup-rule="c 166:* rmw"
```

## Overview

This component is used in conjunction with the **NEST-HW-Bridge** board, which translate **USB** packets (HIL Protocol) into **GPIO**, **I2C** and **UART** commands.

```mermaid
graph LR
    HOST["Host"]
    BRIDGE["Bridge"]
    SUBSYSTEM["Subsystem(s)"]

    HOST -- USB --- BRIDGE
    BRIDGE -- PC104 --- SUBSYSTEM
```

The **PC104** bus provides access to :
- $3 \times$ GPIs
  - `GNSS_PWR_OC`
  - `SPAD_CONFDONE`
  - `SPAD_PGOOD`
- $6 \times$ GPOs
  - `ADCS_BOOT`
  - `EPS_HEARTBEAT_A`
  - `EPS_HEARTBEAT_B`
  - `GNSS_ENABLE`
  - `SPAD_RESET`
  - `SPAD_BKPCFG`
- $2 \times$ I2Cs
  - `MAIN`
  - `EPS`
- $5 \times$ UARTs
  - `ADCS`
  - `UHF_A`
  - `UHF_B`
  - `GNSS_A`
  - `GNSS_B`
- $2 \times$ RS422s
  - `ADCS`
  - `SPAD`

## Example

The topology below shows how to declare and configure all available ports of the bridge.

```yaml title="topology.yaml"
  - name: hil
    type: hil
    config:

      # I2Cs configuration
      i2c:
        main:
          speed: slow
        eps:
          speed: slow

      # UARTs configuration
      uart:
        adcs:
          baudrate: 115200
          stopbits: 1
          parity: none
        uhf_a:
          baudrate: 115200
          stopbits: 1
          parity: none
        uhf_b:
          baudrate: 115200
          stopbits: 1
          parity: none
        gnss_a:
          baudrate: 115200
          stopbits: 1
          parity: none
        gnss_b:
          baudrate: 115200
          stopbits: 1
          parity: none
        adcs_rs422:
          baudrate: 115200
          stopbits: 1
          parity: none
        spad_rs422:
          baudrate: 115200
          stopbits: 1
          parity: none
    ports:
      system:

        # GPIO ports
        - name: gpoAdcsBoot
          type: bool
        - name: gpoEpsHbA
          type: bool
        - name: gpoEpsHbB
          type: bool
        - name: gpoGnssEnable
          type: bool
        - name: gpiGnssPwrOc
          type: bool
        - name: gpiSpadCdone
          type: bool
        - name: gpiSpadPgood
          type: bool
        - name: gpoSpadReset
          type: bool
        - name: gpoSpadBkpcfg
          type: bool

        # I2C ports
        - name: i2cMain
          type: i2c
        - name: i2cEps
          type: i2c

        # UART / RS422 ports
        - name: uartAdcs
          type: bytes
        - name: uartUhfA
          type: bytes
        - name: uartUhfB
          type: bytes
        - name: uartGnssA
          type: bytes
        - name: uartGnssB
          type: bytes
        - name: rs422Adcs
          type: bytes
        - name: rs422Spad
          type: bytes
```

## Reference

### Configuration

I2C ports are configured under the `i2c` key in `config` :

| Name                | Type | Keys           | Description                 |
|---------------------|------|----------------|---------------------------  |
| `i2c`               | map  | `main`, `eps`  | Map of I2C configurations   |

UART ports are configured under the `uart` key in `config` :

| Name                | Type | Keys         | Description                 |
|---------------------|------|--------------|---------------------------  |
| `uart`              | map  | `adcs`, `uhf_a`, `uhf_b`, `gnss_a`, `gnss_b`, `adcs_rs422`, `spad_rs422` | Map of UART configurations  |

Each `i2c` configuration is a map of :

| Name       | Type   | Description                                             |
|------------|--------|---------------------------------------------------------|
| `speed`    | string | Either `slow` (100 kHz) or `fast` (400 kHz)             |

Each `uart` configuration is a map of :

| Name       | Type   | Description                                             |
|------------|--------|---------------------------------------------------------|
| `baudrate` | u32    | Channel baudrate in b/s                                 |
| `stopbits` | u8     | Number of stop bits, either `1` or `2`                  |
| `parity`   | string | Parity bit, either `none`, `even` or `odd`              |

### System ports

| Name              | Type              | Description                               |
|------------------ |-------------------|-------------------------------------------|
| `gpoAdcsBoot`     | bool (output)     | `ADCS BOOT` pin; Reset to `false`         |
| `gpoEpsHbA`       | bool (output)     | `EPS HEARTBEAT A` pin; Reset to `false`   |
| `gpoEpsHbB`       | bool (output)     | `EPS HEARTBEAT B` pin; Reset to `false`   |
| `gpoGnssEnable`   | bool (output)     | `GNSS ENABLE` pin; Reset to `false`       |
| `gpiGnssPwrOc`    | bool (input)      | `GNSS PWR OC` pin; Reset to `false`       |
| `gpiSpadCdone`    | bool (input)      | `SPAD CONFDONE` pin; Reset to `false`     |
| `gpiSpadPgood`    | bool (input)      | `SPAD PGOOD` pin; Reset to `false`        |
| `gpoSpadReset`    | bool (output)     | `SPAD RESET` pin; Reset to `false`        |
| `gpoSpadBkpcfg`   | bool (output)     | `SPAD BKPCFG` pin; Reset to `false`       |
| `i2cMain`         | i2c               | `MAIN I2C` port                           |
| `i2cEps`          | i2c               | `EPS I2C` port                            |
| `uartAdcs`        | bytes             | `ADCS UART` port                          |
| `uartUhfA`        | bytes             | `UHF A UART` port                         |
| `uartUhfB`        | bytes             | `UHF B UART` port                         |
| `uartGnssA`       | bytes             | `GNSS A UART` port                        |
| `uartGnssB`       | bytes             | `GNSS B UART` port                        |
| `rs422Adcs`       | bytes             | `ADCS RS422` port                         |
| `rs422Spad`       | bytes             | `SPAD RS422` port                         |

### Environment ports

This component has no environment ports.

### Commands

This component supports no command.

### Events

This component doesn't emit events.

## Limitations

- **Fixed set of channels**: The bridge has a fixed set of buses which were defined at the time of developpement.
- **Configuration fixed at startup**: I2C speeds and UART stop bits / parity / baudrates are set once at startup from the topology. They cannot be changed during the simulation.

