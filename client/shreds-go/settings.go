package main

import (
	"errors"
	"io/fs"
	"log"
	"net/url"
	"os"
	"strings"

	"github.com/joho/godotenv"

	solanastream "github.com/ValidatorsDAO/solana-stream/package/go"
)

// loadSettings reads SHREDS_ENDPOINT and X_TOKEN from the environment, or from the file .env.
func loadSettings() (solanastream.ShredsConfig, error) {
	if err := godotenv.Load(); err != nil && !errors.Is(err, fs.ErrNotExist) {
		// The error of the parser can have a line of the file in it, and so a token.
		return solanastream.ShredsConfig{}, errors.New(".env cannot be read: it needs lines like NAME=value")
	}
	config := solanastream.ShredsConfig{
		Endpoint: strings.TrimSpace(os.Getenv("SHREDS_ENDPOINT")),
		XToken:   strings.TrimSpace(os.Getenv("X_TOKEN")),
	}
	if config.Endpoint == "" {
		return config, errors.New("SHREDS_ENDPOINT is not set: copy .env.example to .env and fill it in")
	}
	if config.XToken != "" && unencrypted(config.Endpoint) {
		log.Print("X_TOKEN is sent unencrypted: use a quic:// or https:// endpoint, or leave X_TOKEN out if your " +
			"provider knows you by your IP address")
	}
	return config, nil
}

func unencrypted(endpoint string) bool {
	parsed, err := url.Parse(endpoint)
	if err != nil || parsed.Scheme != "http" {
		return false
	}
	host := parsed.Hostname()
	return host != "localhost" && host != "127.0.0.1" && host != "::1"
}
