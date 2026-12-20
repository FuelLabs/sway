# Getting Started

## Installing the `Fuel` toolchain

Please visit the Fuel [Installation Guide](https://docs.fuel.network/guides/installation) to install the Fuel toolchain binaries and prerequisites.

## Selecting a project toolchain

Create a `fuel-toolchain.toml` file in your project root to select a toolchain for that project. When you run a managed binary such as `forc` from the project directory, `fuelup` uses this file instead of the default toolchain:

```toml
[toolchain]
channel = "testnet"

[components]
forc = "<FORC_SEMVER>"
```

The `channel` can be `mainnet`, `testnet`, or a published dated `latest-YYYY-MM-DD` or `nightly-YYYY-MM-DD` channel. In `[components]`, you can pin component versions or specify absolute or relative paths to local executables. Commit this file with your project to make the toolchain choice visible to other developers and CI.

See the [`fuelup` overrides guide](https://github.com/FuelLabs/fuelup/blob/master/docs/src/overrides.md) for the complete format and examples.

## Sway Quickstart

Check out the [Developer Quickstart Guide](https://docs.fuel.network/guides/quickstart/) for a step-by-step guide on building a fullstack dapp on Fuel. The guide will walk you through writing a smart contract, setting up a wallet, and building a frontend to interact with your contract.
