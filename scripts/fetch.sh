#!/usr/bin/env bash
# Download the CTA static GTFS into data/. RT needs the key; use `cta-gtfs-fixer serve` or fix-rt.
set -euo pipefail
mkdir -p data
curl -fsSL -o data/google_transit.zip https://www.transitchicago.com/downloads/sch_data/google_transit.zip
echo "fetched data/google_transit.zip"
