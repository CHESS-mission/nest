---
title: Debug
---

# Debug Component

A debug component made to test the HIL component. This component should be discontinued in favor of a cleaner implementation.

## Overview

This component is used to test other components, called **Device Under Test** (**DUT**) here.

```mermaid
graph LR
    DEBUG["Debug"]
    DUT["DUT"]

    DEBUG -- "GPIO(s)" --- DUT
    DEBUG -- "I2C(s)" --- DUT
    DEBUG -- "UART(s)" --- DUT
```

## Example

The topology below shows how to declare an arbitrary number of `gpio`, `i2c` and `uart` ports :

```yaml title="topology.yaml"
  - name: debug
    type: debug
    ports:
      system:

        # GPIO ports
        - name: gpio1
          type: bool
        - name: gpio2
          type: bool

        # I2C ports
        - name: i2c1
          type: i2c
        - name: i2c2
          type: i2c

        # UART ports
        - name: uart1
          type: bytes
        - name: uart2
          type: bytes
```

## Reference

### Configuration

This component supports no configuration.

### System ports

This component accepts an arbitrary number of ports of any type.

| Name              | Type              | Description                               |
|------------------ |-------------------|-------------------------------------------|
| `gpio*`           | bool              | A GPIO port with a unique `name` in place of the wildcard (`*`) |
| `i2c*`            | i2c               | An I2C port with a unique `name` in place of the wildcard (`*`) |
| `uart*`           | bytes             | A UART port with a unique `name` in place of the wildcard (`*`) |

### Environment ports

This component has no environment ports.

### Commands

This component support the following commands :
| Command                             | Args  | Description                                   |
|-------------------------------------|-------|-----------------------------------------------|
| `list`                              | `{}`  | List all registered ports                     |
| `gpio set\|reset\|get <name>`       | `{}`  | Set (1), reset (0) or get `name` GPIO         |
| `i2c write <name> <addr> <hex...>`  | `{}`  | Write `hex...` bytes at `addr` to `name` I2C  |
| `i2c read <name> <addr> <len>`      | `{}`  | Read `len` bytes at `addr` from `name` I2C    |
| `uart send <name> <hex...>`         | `{}`  | Send `hex...` bytes to `name` UART            |
| `uart text <name> <text>`           | `{}`  | Write `text` to `name` UART (accept escapes: \\r \\n \\t \\\\) |

### Events

This component doesn't emit events.

## Limitations

- **Fixed set of channels**: The bridge has a fixed set of buses which were defined at the time of developpement.
- **Configuration fixed at startup**: I2C speeds and UART stop bits / parity / baudrates are set once at startup from the topology. They cannot be changed during the simulation.

