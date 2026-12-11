# Add support for a device

[Русский](DEVICE-SUPPORT.md) · English

## Gather device information

1. Note the exact model and connection. The same device can use different protocols over Bluetooth, a cable, and its 2.4 GHz receiver. Check each connection you want to support.
2. Open **Help → Connection report**, choose the device, and record its identifiers. For USB, capture the VID, PID, HID usage page, and usage. For Bluetooth, check for the standard Battery Service (`0x180F`).
3. Compare two or more readings with the vendor app, including what happens when you connect a cable, disconnect, sleep, and wake. Note which connections can report the battery level.
4. Share a redacted excerpt. Remove serial numbers, Bluetooth addresses, unique device paths, usernames, and details of unrelated devices. For a device BatteryHub already recognizes, describe the missing feature or incorrect reading.

## Use AI to work on a patch

1. Fork the repo and build the unmodified project with the [build instructions](../README.en.md#build-from-source). Have the assistant examine `src/drivers/mod.rs`, `src/drivers/drivercore.rs`, and the nearest driver that uses the same protocol. For USB HID see `src/hid.rs` and `src/discover.rs`. For Bluetooth start with `src/ble.rs` and `src/drivers/bluetooth.rs`.
2. Check if an exact device identifier can be added to an existing driver. If the protocol is different, supply its documentation or small, redacted read-only responses with known battery levels. Verify the match independently. Sharing a vendor ID or brand does not establish protocol compatibility.
3. Add parser tests covering valid readings, short packets, a different report ID, an unknown battery level, and the charging state if the protocol supplies it. Distinguish an unavailable reading from `0%` and limit the driver to the supported interface.
4. Review the patch, run `cargo test --locked --lib --bins`, and test with the physical device if possible. Check that sleep and disconnection complete cleanly without frequent retries, hangs, or the new driver taking over other devices.
5. [Open an issue](https://github.com/DJ1BA/BatteryHub/issues/new/choose) if the protocol needs investigation. If you have a working patch, open a pull request. Include the model, connection, identifiers, protocol sources, changes, and checks performed on hardware.

## Example AI prompt

> Help me add battery readings to BatteryHub for **[model]** over **[connection]**. Its identifiers are **[VID:PID / HID usage / UUID]**. I have **[protocol documentation or redacted read-only responses]** and the vendor app’s readings. Find the closest existing driver, suggest a small Rust patch, explain how the fields match the examples, and add parser tests. Match only this model and interface, and use only confirmed read operations. List the missing observations if there is not enough information.

Battery readings and hardware controls can use separate interfaces. Start with confirmed battery reads. Audio controls require a compatible interface and separate tests with the actual headset.
