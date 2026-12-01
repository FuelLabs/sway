# Dependencies

Forc has a dependency management system which can pull packages using `git`, `ipfs`, `path`, or the community `registry`. This allows users to build and share Forc libraries.

## Adding Dependencies

You can add dependencies manually in your `Forc.toml`, or by using the `forc add` command.

### Using `forc add`

The `forc add` CLI supports various sources and optional flags:

```bash
forc add <dep> [--path <PATH>] [--git <URL> --tag <TAG>] [--ipfs <CID>] [--contract-dep]
```

#### Add Examples

* From a Git branch:

  ```bash
  forc add custom_lib --git https://github.com/FuelLabs/custom_lib --branch master
  ```

* From a local path:

  ```bash
  forc add custom_lib --path ../custom_lib
  ```

* From IPFS:

  ```bash
  forc add custom_lib --ipfs QmYwAPJzv5CZsnA...
  ```

* From registry (forc.pub):

  ```bash
  forc add custom_lib@0.0.1
  ```

* Add as a contract dependency:

  ```bash
  forc add my_contract --git https://github.com/example/contract --contract-dep
  ```

Optional:

* `--salt <HEX>` for custom contract salt.
* `--package <NAME>` to target a specific package in a workspace.
* `--manifest-path <PATH>` to specify a manifest file.

> ⚠️ **Note:**
> We do not currently support offline mode for projects that use **registry** sources.
> Also wildcard declarations `(ex: custom_lib = *)` to get the latest version available for that package or caret declarations `(ex: custom_lib = ^0.1)` to get `SemVer` compatible latest available option for a given dependency is not supported yet.

Once the package is added, running `forc build` will automatically fetch and resolve the dependencies.

### Manually Editing `Forc.toml`

If your `Forc.toml` doesn't already have a `[dependencies]` or `[contract-dependencies]` table, add one. Below, list the package name and its source.

#### Local Path

```toml
[dependencies]
custom_lib = { path = "../custom_lib" }
```

#### Git Source

A Git dependency takes the URL of the repository and, optionally, one reference: a `tag`, a `branch` or a `rev` (a commit hash). Without a reference, Forc uses the default branch of the repository.

```toml
[dependencies]
custom_lib = { git = "https://github.com/FuelLabs/custom_lib", tag = "v1.0.0" }
```

Forc finds the package by its name in the repository, so the package does not need to be at the root of the repository. A `tag` or a `rev` gives the same source for each build. The standard library is a Git dependency of this kind: for a package that does not declare `std`, Forc adds a dependency on the Sway repository at the tag of the `forc` version.

#### IPFS Source

```toml
[dependencies]
custom_lib = { ipfs = "QmYwAPJzv5CZsnA..." }
```

#### Registry Source (forc.pub)

```toml
[dependencies]
custom_lib = "0.0.1"
```

> **Note:**
> The registry does not accept new packages or new versions, and the `forc publish` command is removed. The versions that the registry has still resolve. For a new library, use a Git source.

#### Packages of One Git Repository

A package in a Git repository can depend on the other packages of that repository by `path`. This is the `Forc.toml` of a package `outer` that uses a package `inner` from the same repository:

```toml
[dependencies]
inner = { path = "../inner" }
```

When a project depends on `outer` by `git`, Forc takes `inner` from the same repository at the same commit. A project that also depends on `inner` by `git` gets one copy of `inner`. Use the same URL and the same reference in the two entries:

```toml
[dependencies]
inner = { git = "https://github.com/FuelLabs/custom_libs", tag = "v1.0.0" }
outer = { git = "https://github.com/FuelLabs/custom_libs", tag = "v1.0.0" }
```

This applies when one package in the repository has the name `inner`. If more packages have that name, Forc uses the package at the given path for `outer`, and the project gets a second copy for its own entry.

## Removing Dependencies

You can remove one or more dependencies using the `forc remove` command:

```bash
forc remove <dep> [--contract-dep] [--package <NAME>] [--manifest-path <PATH>]
```

### Remove Examples

* Remove from `[dependencies]`:

  ```bash
  forc remove custom_lib
  ```

* Remove from `[contract-dependencies]`:

  ```bash
  forc remove my_contract --contract-dep
  ```

* Target a specific package in a workspace:

  ```bash
  forc remove custom_lib --package my_project
  ```

## The Lock File

The first build of a project writes a `Forc.lock` file next to the manifest. For each git dependency, this file records the commit that the build used. Later builds use the same commits, so a branch or a tag that moves on the remote does not change the build. Commit the file together with the project to get the same dependencies on each machine.

A change to a dependency in `Forc.toml` updates only the entries that the change affects. With the `--locked` flag, a build stops with an error when the lock file needs a change, and the file stays as it is.

## Updating Dependencies

To update dependencies in your Forc directory you can run:

```bash
forc update
```

For path and ipfs dependencies this will have no effect. For git dependencies with a branch reference, this will update the project to use the latest commit for the given branch.
