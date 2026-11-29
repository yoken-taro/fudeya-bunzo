#!/bin/sh
# VPS 上で実行: 最新のコードをビルドして入れ替える
#   ~/src/fudeya-bunzo/api/deploy/deploy.sh [branch]
set -eu
BRANCH="${1:-main}"
cd "$HOME/src/fudeya-bunzo"
git fetch -q origin
git checkout -q "$BRANCH"
git pull -q --ff-only origin "$BRANCH"
cd api
"$HOME/.cargo/bin/cargo" build --release --locked
sudo install -m 755 target/release/fudeya-api /usr/local/bin/fudeya-api.new
sudo mv /usr/local/bin/fudeya-api /usr/local/bin/fudeya-api.prev 2>/dev/null || true
sudo mv /usr/local/bin/fudeya-api.new /usr/local/bin/fudeya-api
sudo install -m 644 deploy/fudeya-api.service /etc/systemd/system/fudeya-api.service
sudo systemctl daemon-reload
sudo systemctl restart fudeya-api
sleep 2
curl -fsS http://127.0.0.1:8080/health && echo " <- health"
curl -fsS http://127.0.0.1:8080/api/v1/status && echo
echo "rollback: sudo mv /usr/local/bin/fudeya-api.prev /usr/local/bin/fudeya-api && sudo systemctl restart fudeya-api"
