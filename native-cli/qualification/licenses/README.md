# Kept license texts

generate-notices.mjs reads `<name>@<version>/` for a crate whose published package has no license file with its
complete terms. Each text is taken from the crate's repository at the commit its `.cargo_vcs_info.json` names, except:

- `siphasher@1.0.3`: the package and its repository (jedisct1/rust-siphash) hold only COPYING, which names
  MIT/Apache-2.0 without their terms. Apache-2.0 is selected; the text is https://www.apache.org/licenses/LICENSE-2.0.txt.
- `pdqselect@0.1.0`: the package names no repository and holds no license file. Apache-2.0 is selected (from
  `Apache-2.0/MIT`); the text is the same apache.org text.
- `sparopt@0.3.6`: native-query's vendored copy (license-policy.json `vendored`), with the published crate's texts.
