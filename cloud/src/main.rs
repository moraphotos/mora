use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(
    name = "mora-cloud",
    version,
    about = "Mora Cloud control plane + Mora Link relay"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run the cloud and relay listeners.
    Serve(mora_cloud::Config),
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "mora_cloud=info,tower_http=info".into()),
        )
        .init();
    match Cli::parse().cmd {
        Cmd::Serve(cfg) => mora_cloud::serve(cfg).await,
    }
}
