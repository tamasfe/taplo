use taplo_common::environment::Environment;

use crate::{
    args::{TaploArgs, TaploCommand},
    Taplo,
};

mod config;
mod format;
#[cfg(feature = "lint")]
mod lint;
#[cfg(feature = "lsp")]
mod lsp;
mod queries;

#[cfg(feature = "toml-test")]
mod toml_test;

impl<E: Environment> Taplo<E> {
    pub async fn execute(&mut self, taplo: TaploArgs) -> Result<(), anyhow::Error> {
        self.colors = match taplo.colors {
            crate::args::Colors::Auto => self.env.atty_stderr(),
            crate::args::Colors::Always => true,
            crate::args::Colors::Never => false,
        };

        match taplo.cmd {
            #[cfg(feature = "completions")]
            TaploCommand::Completions { shell } => {
                use anyhow::anyhow;
                use clap::CommandFactory;
                use clap_complete::{generate, shells::Shell};
                use std::{io::stdout, str::FromStr};

                let shell = Shell::from_str(&shell).map_err(|e| anyhow!(e))?;
                generate(
                    shell,
                    &mut TaploArgs::command(),
                    TaploArgs::command().get_bin_name().unwrap(),
                    &mut stdout(),
                );
                Ok(())
            }
            TaploCommand::Config { cmd } => self.execute_config(cmd).await,
            TaploCommand::Format(fmt) => self.execute_format(fmt).await,
            TaploCommand::Get(cmd) => self.execute_get(cmd).await,
            #[cfg(feature = "lint")]
            TaploCommand::Lint(cmd) => self.execute_lint(cmd).await,
            #[cfg(feature = "lsp")]
            TaploCommand::Lsp { cmd } => self.execute_lsp(cmd).await,
            #[cfg(feature = "toml-test")]
            TaploCommand::TomlTest {} => self.execute_toml_test().await,
        }
    }
}

#[cfg(all(test, feature = "completions"))]
mod tests {
    use clap::CommandFactory;
    use clap_complete::{generate, shells::Shell};

    use crate::args::TaploArgs;

    #[test]
    fn zsh_completions_include_aliases_and_files() {
        let mut buffer = Vec::new();
        generate(Shell::Zsh, &mut TaploArgs::command(), "taplo", &mut buffer);
        let completion = String::from_utf8(buffer).unwrap();

        for alias in ["fmt"] {
            assert!(
                completion.contains(&format!("({alias})")),
                "missing completion case for alias `{alias}`"
            );
        }
        #[cfg(feature = "lint")]
        for alias in ["check", "validate"] {
            assert!(
                completion.contains(&format!("({alias})")),
                "missing completion case for alias `{alias}`"
            );
        }
        assert!(completion.contains("::files -- Paths or glob patterns to TOML documents:_files"));
        assert!(completion.contains(":STDIN_FILEPATH:_files"));
    }
}
