use clap::{Parser, Subcommand};
use cu_benchmark::chain::wallets::load_or_generate_master_keypair;
use cu_benchmark::rpc::{read_load, stream, tx_land};
use solana_client::rpc_client::RpcClient;
use solana_sdk::signature::Signer;

const PUBLIC_DEVNET: &str = "https://api.devnet.solana.com";

#[derive(Parser, Debug)]
#[command(name = "triton-bench")]
#[command(about = "RPC infrastructure probes; reported rates do not measure gameplay throughput")]
struct Cli {
    #[arg(long, env = "SOLANA_RPC_URL")]
    triton_url: Option<String>,

    #[arg(long, default_value = PUBLIC_DEVNET)]
    baseline_url: String,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand, Debug)]
enum Command {
    ReadLoad {
        #[arg(long, default_value = "200")]
        requests: usize,
        #[arg(long, default_value = "1,8,16,32,64,128")]
        levels: String,
    },
    TxLand {
        #[arg(long, default_value = "10")]
        count: usize,
    },
    Stream {
        #[arg(long)]
        ws_url: Option<String>,
        #[arg(long, default_value = "20")]
        messages: usize,
        #[arg(long, default_value = "15")]
        window: u64,
    },
    Geyser {
        #[arg(long, env = "GEYSER_GRPC_URL")]
        grpc_url: Option<String>,
        #[arg(long, env = "GEYSER_X_TOKEN")]
        x_token: Option<String>,
        #[arg(long, default_value = "20")]
        messages: usize,
        #[arg(long, default_value = "15")]
        window: u64,
    },
    All,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let triton = cli
        .triton_url
        .clone()
        .ok_or_else(|| anyhow::anyhow!("set --triton-url or $SOLANA_RPC_URL"))?;

    let workload = match &cli.command {
        Command::ReadLoad { .. } => "generic RPC reads",
        Command::TxLand { .. } => "signed Memo transactions",
        Command::Stream { .. } => "WebSocket slot notifications",
        Command::Geyser { .. } => "gRPC slot notifications",
        Command::All => "generic reads, Memo transactions and slot notifications",
    };
    println!("Measurement scope: RPC infrastructure probe ({workload}).");
    println!("Reported rates measure probe traffic, not XFChess games or moves per second.");

    if matches!(
        cli.command,
        Command::ReadLoad { .. } | Command::TxLand { .. } | Command::All
    ) {
        let endpoint = triton.clone();
        let baseline = cli.baseline_url.clone();
        tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
            let endpoint_hash = RpcClient::new(endpoint).get_genesis_hash()?;
            let baseline_hash = RpcClient::new(baseline).get_genesis_hash()?;
            anyhow::ensure!(
                endpoint_hash == baseline_hash,
                "endpoints use different clusters; set --baseline-url to the same cluster"
            );
            Ok(())
        })
        .await??;
    }

    match &cli.command {
        Command::ReadLoad { requests, levels } => {
            run_read_load(&triton, &cli.baseline_url, *requests, levels).await?;
        }
        Command::TxLand { count } => {
            run_tx_land(&triton, &cli.baseline_url, *count).await?;
        }
        Command::Stream {
            ws_url,
            messages,
            window,
        } => {
            let url = ws_url.clone().unwrap_or_else(|| stream::to_ws(&triton));
            stream::run(&url, *messages, *window).await?;
        }
        Command::Geyser {
            grpc_url,
            x_token,
            messages,
            window,
        } => {
            run_geyser(
                &triton,
                grpc_url.clone(),
                x_token.clone(),
                *messages,
                *window,
            )
            .await?;
        }
        Command::All => {
            run_read_load(&triton, &cli.baseline_url, 200, "1,8,16,32,64,128").await?;
            run_tx_land(&triton, &cli.baseline_url, 10).await?;
            // WS stream probe builds everywhere; gRPC Geyser only with --features geyser.
            if let Err(e) = stream::run(&stream::to_ws(&triton), 20, 15).await {
                eprintln!("   stream probe: {e}");
            }
            run_geyser(&triton, None, None, 20, 15).await?;
        }
    }

    Ok(())
}

fn parse_levels(s: &str) -> Vec<usize> {
    s.split(',')
        .filter_map(|p| p.trim().parse::<usize>().ok())
        .filter(|&n| n > 0)
        .collect()
}

async fn run_read_load(
    triton: &str,
    baseline: &str,
    requests: usize,
    levels: &str,
) -> anyhow::Result<()> {
    let levels = parse_levels(levels);
    let targets = vec![
        read_load::Target {
            name: "Triton".into(),
            url: triton.to_string(),
        },
        read_load::Target {
            name: "public devnet".into(),
            url: baseline.to_string(),
        },
    ];
    read_load::run(&targets, &levels, requests).await
}

async fn run_tx_land(triton: &str, baseline: &str, count: usize) -> anyhow::Result<()> {
    let master = load_or_generate_master_keypair()?;

    // Cheap balance gate: memo txs cost the base fee (5000 lamports) each.
    let rpc = RpcClient::new(triton.to_string());
    let balance = rpc.get_balance(&master.pubkey())?;
    let needed = u64::try_from(count)?
        .checked_mul(10_000)
        .and_then(|fees| fees.checked_add(1_000_000))
        .ok_or_else(|| anyhow::anyhow!("transaction funding amount overflow"))?;
    if balance < needed {
        anyhow::bail!(
            "master {} has {:.4} SOL — fund it (https://faucet.solana.com/) then retry",
            master.pubkey(),
            balance as f64 / 1_000_000_000.0
        );
    }
    println!(
        "   master {} · {:.4} SOL",
        master.pubkey(),
        balance as f64 / 1_000_000_000.0
    );

    println!("\n╔══════════════════════════════════════════════════════════╗");
    println!("║  TX LANDING TEST  (submit + confirm timing)                  ║");
    println!("╚══════════════════════════════════════════════════════════╝");

    let triton = triton.to_string();
    let baseline = baseline.to_string();
    // RpcClient is blocking — run the whole comparison off the async runtime.
    let reports = tokio::task::spawn_blocking(move || {
        vec![
            tx_land::run("Triton", &triton, &master, count),
            tx_land::run("public devnet", &baseline, &master, count),
        ]
    })
    .await?;

    tx_land::print_summary(&reports);
    Ok(())
}

#[cfg(feature = "geyser")]
fn derive_geyser(
    triton: &str,
    grpc_url: Option<String>,
    x_token: Option<String>,
) -> (String, Option<String>) {
    // Token is the last path segment of the Triton URL (…rpcpool.com/<token>).
    let token = x_token.or_else(|| {
        triton
            .rsplit('/')
            .next()
            .filter(|s| s.len() >= 16)
            .map(|s| s.to_string())
    });
    // gRPC host = the HTTP host without the token path, on https (tonic uses :443).
    let url = grpc_url.unwrap_or_else(|| {
        let host = triton
            .trim_start_matches("https://")
            .trim_start_matches("http://")
            .split('/')
            .next()
            .unwrap_or(triton);
        format!("https://{host}")
    });
    (url, token)
}

#[cfg(feature = "geyser")]
async fn run_geyser(
    triton: &str,
    grpc_url: Option<String>,
    x_token: Option<String>,
    messages: usize,
    window: u64,
) -> anyhow::Result<()> {
    use cu_benchmark::rpc::geyser;
    let (url, token) = derive_geyser(triton, grpc_url, x_token);
    geyser::run(&url, token, messages, window).await
}

#[cfg(not(feature = "geyser"))]
async fn run_geyser(
    _triton: &str,
    _grpc_url: Option<String>,
    _x_token: Option<String>,
    _messages: usize,
    _window: u64,
) -> anyhow::Result<()> {
    println!("\n   Geyser probe not compiled in.");
    println!(
        "   Rebuild with: cargo run -p cu_benchmark --bin triton-bench --features geyser -- geyser"
    );
    Ok(())
}
