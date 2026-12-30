use std::{
    env,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

use clap::{Parser, Subcommand};
use r2_uploader::purge_cloudflare_cache;
use reqwest::{header::HeaderMap, Client, StatusCode};

#[path = "upload_bin_to_r2/artifact.rs"]
mod artifact;

use artifact::{find_binary_file, get_content_type, read_version_from_cargo_toml};

/// CLI arguments.
#[derive(Parser, Debug)]
#[command(
    author,
    about = "Cloudflare R2 and cache management tool",
    disable_version_flag(true)
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Upload compiled binary to Cloudflare R2.
    Upload {
        /// Name of the binary.
        #[arg(long)]
        name: String,

        /// Version of the binary (optional, reads from Cargo.toml if not provided).
        #[arg(long)]
        binary_version: Option<String>,

        /// Custom file path to upload (optional).
        #[arg(long)]
        file_path: Option<String>,

        /// Target directory (default: ./target/release).
        #[arg(long, default_value = "./target/release")]
        target_dir: String,
    },
    /// Purge Cloudflare cache for specified URLs.
    Purge {
        /// URLs to purge from cache.
        #[arg(short, long, value_delimiter = ',')]
        files: Vec<String>,
    },
}

fn build_auth_headers(content_type: &'static str) -> Option<HeaderMap> {
    let mut headers = HeaderMap::new();

    if let Ok(token) = env::var("CLOUDFLARE_API_TOKEN") {
        println!("🔑 Using API Token authentication");
        let value = format!("Bearer {token}").parse().ok()?;
        headers.insert(reqwest::header::AUTHORIZATION, value);
    } else {
        let email = env::var("CLOUDFLARE_EMAIL").ok().or_else(|| {
            eprintln!("❌ Missing CLOUDFLARE_EMAIL");
            None
        })?;
        let api_key = env::var("CLOUDFLARE_API_KEY").ok().or_else(|| {
            eprintln!("❌ Missing CLOUDFLARE_API_KEY");
            None
        })?;
        println!("🔑 Using API Key authentication");
        headers.insert("X-Auth-Email", email.parse().ok()?);
        headers.insert("X-Auth-Key", api_key.parse().ok()?);
    }

    headers.insert("Content-Type", content_type.parse().ok()?);
    println!("📄 Content-Type: {content_type}");
    Some(headers)
}

async fn put_object(
    client: &Client,
    url: &str,
    headers: HeaderMap,
    buffer: Vec<u8>,
    display_path: &Path,
    object_key: &str,
    label: &str,
) -> bool {
    println!(
        "📤 Uploading {} to R2 as {object_key}",
        display_path.display()
    );

    let response = match client.put(url).headers(headers).body(buffer).send().await {
        Ok(resp) => resp,
        Err(e) => {
            eprintln!("❌ HTTP request failed for {label} path: {e}");
            return false;
        }
    };

    if response.status() == StatusCode::OK {
        println!("✅ Successfully uploaded to R2: {object_key}");
        true
    } else {
        let status = response.status();
        let body = response
            .text()
            .await
            .unwrap_or_else(|_| "Unknown error".into());
        eprintln!("❌ Upload failed for {label} path: {status} - {body}");
        false
    }
}

/// Uploads a compiled Rust binary to both the versioned and `latest` Cloudflare R2 paths.
pub async fn upload_compiled_binary_to_r2(
    binary_name: &str,
    version: &str,
    file_path: Option<&str>,
    target_dir: &str,
) -> bool {
    let binary_path = match file_path {
        Some(path) => PathBuf::from(path),
        None => match find_binary_file(binary_name, target_dir) {
            Some(path) => path,
            None => {
                eprintln!(
                    "❌ Could not find binary file for '{binary_name}' in directory '{target_dir}'"
                );
                eprintln!("💡 Use --file-path to specify a custom file path");
                return false;
            }
        },
    };

    println!("🔍 Reading file from: {}", binary_path.display());
    let mut file = match File::open(&binary_path) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("❌ Failed to open file {}: {e}", binary_path.display());
            return false;
        }
    };

    let mut buffer = Vec::new();
    if let Err(e) = file.read_to_end(&mut buffer) {
        eprintln!("❌ Failed to read binary {}: {e}", binary_path.display());
        return false;
    }

    let Ok(account_id) = env::var("CLOUDFLARE_ACCOUNT_ID") else {
        eprintln!("❌ Missing CLOUDFLARE_ACCOUNT_ID");
        return false;
    };
    let Ok(bucket_name) = env::var("CLOUDFLARE_R2_BUCKET") else {
        eprintln!("❌ Missing CLOUDFLARE_R2_BUCKET");
        return false;
    };

    let content_type = get_content_type(&binary_path);
    let Some(headers) = build_auth_headers(content_type) else {
        return false;
    };

    let base_url = format!(
        "https://api.cloudflare.com/client/v4/accounts/{account_id}/r2/buckets/{bucket_name}/objects"
    );
    let versioned_key = format!("bin/{binary_name}/{version}/{binary_name}");
    let latest_key = format!("bin/latest/{binary_name}");
    let client = Client::new();

    if !put_object(
        &client,
        &format!("{base_url}/{versioned_key}"),
        headers.clone(),
        buffer.clone(),
        &binary_path,
        &versioned_key,
        "versioned",
    )
    .await
    {
        return false;
    }

    put_object(
        &client,
        &format!("{base_url}/{latest_key}"),
        headers,
        buffer,
        &binary_path,
        &latest_key,
        "latest",
    )
    .await
}

#[tokio::main]
async fn main() {
    dotenvy::dotenv().ok();
    let cli = Cli::parse();

    match cli.command {
        Commands::Upload {
            name,
            binary_version,
            file_path,
            target_dir,
        } => {
            let version = match binary_version {
                Some(v) => v,
                None => {
                    println!("🔍 No version specified, reading from Cargo.toml...");
                    match read_version_from_cargo_toml(&name) {
                        Ok(v) => {
                            println!("📋 Found version {v}");
                            v
                        }
                        Err(e) => {
                            eprintln!("❌ Error reading version: {e}");
                            std::process::exit(1);
                        }
                    }
                }
            };

            println!("🔄 Uploading {name} (version {version}) to R2...");
            if upload_compiled_binary_to_r2(&name, &version, file_path.as_deref(), &target_dir)
                .await
            {
                println!("✅ Upload succeeded!");
            } else {
                eprintln!("❌ Upload failed.");
                std::process::exit(1);
            }
        }
        Commands::Purge { files } => {
            if files.is_empty() {
                eprintln!(
                    "❌ No files specified for purging. Use --files to specify URLs to purge."
                );
                std::process::exit(1);
            }

            println!("🧹 Starting cache purge operation...");
            if purge_cloudflare_cache(files).await {
                println!("✅ Cache purge succeeded!");
            } else {
                eprintln!("❌ Cache purge failed.");
                std::process::exit(1);
            }
        }
    }
}
