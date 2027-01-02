# Your computers, linked by a Google account

Sign in with the same Google account in Zerux on each of your computers, and they find each other: the threads and terminals of the others open in your window. No pairing link, no open port and no SSH on the computers; each keeps a connection to a small account server open. You run that server yourself, on a machine with a domain.

**What to know first.** HTTPS ends on the server, and the server arranges who connects to whom. Whoever has root there could use Zerux on your computers, terminals included. Use only a server you trust.

Whoever gets into your Google account gets into the computers you publish. **Require approval for new devices** in Settings > Sharing & access stops that: a new device then shows a number and waits until you approve it on the computer. It is off until you turn it on, for each computer by itself.

The steps are for Ubuntu or Debian with nginx. Replace `connect.example.com` with your domain. Run everything as root.

## 1. DNS

Point both `connect.example.com` and `*.connect.example.com` to the server. Each computer gets a name of its own below the domain.

## 2. The Google client

In the [Google Cloud console](https://console.cloud.google.com/apis/credentials) create an OAuth client of the type **Web application** with this authorized redirect URI:

```
https://connect.example.com/signin/google
```

Download its JSON file and save it as `/etc/zerux-connect/google-oauth.json`, readable by root only.

## 3. The service

Build it on a Linux machine with Rust, from this repository, and copy it to the server:

```sh
cargo build --release -p zerux-connect
install -m 755 target/release/zerux-connect /usr/local/bin/zerux-connect
```

```sh
useradd --system --no-create-home --gid www-data --shell /usr/sbin/nologin zerux-connect
```

Save this as `/etc/systemd/system/zerux-connect.service`. Only the addresses in `ALLOWED_EMAILS`, separated by commas, can sign in; each has computers of its own.

```ini
[Unit]
Description=Zerux account server
After=network-online.target
Wants=network-online.target

[Service]
User=zerux-connect
Group=www-data
Environment=PUBLIC_URL=https://connect.example.com
Environment=LISTEN=127.0.0.1:7810
Environment=ALLOWED_EMAILS=you@gmail.com
Environment=DATA_DIR=/var/lib/zerux-connect
Environment=CERTIFICATES_DIR=/var/lib/zerux-certificates
Environment=GOOGLE_OAUTH_FILE=%d/google-oauth.json
LoadCredential=google-oauth.json:/etc/zerux-connect/google-oauth.json
ExecStart=/usr/local/bin/zerux-connect
Restart=always
RestartSec=2
# nginx (group www-data) reads the certificates; everything else stays private.
StateDirectory=zerux-connect zerux-certificates
StateDirectoryMode=0750
UMask=0077
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes
PrivateDevices=yes
CapabilityBoundingSet=
RestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX

[Install]
WantedBy=multi-user.target
```

```sh
systemctl daemon-reload && systemctl enable --now zerux-connect
```

## 4. HTTPS

Get a certificate for the domain itself, for example with `certbot certonly --nginx -d connect.example.com`. The service gets those of the computers from Let's Encrypt and renews them.

Save this as `/etc/nginx/sites-available/zerux-connect`:

```nginx
map $http_upgrade $zerux_connect_upgrade {
    default upgrade;
    ''      close;
}
limit_req_zone $binary_remote_addr zone=zerux_connect:1m rate=30r/m;

server {
    listen 443 ssl;
    listen [::]:443 ssl;
    server_name connect.example.com;
    ssl_certificate /etc/letsencrypt/live/connect.example.com/fullchain.pem;
    ssl_certificate_key /etc/letsencrypt/live/connect.example.com/privkey.pem;

    access_log off;
    proxy_http_version 1.1;
    proxy_set_header Host $host;
    proxy_set_header Upgrade $http_upgrade;
    proxy_set_header Connection $zerux_connect_upgrade;
    proxy_buffering off;
    proxy_read_timeout 3600s;
    proxy_send_timeout 3600s;

    location ~ ^/(signin|api/token) {
        limit_req zone=zerux_connect burst=20 nodelay;
        limit_req_status 429;
        proxy_pass http://127.0.0.1:7810;
    }
    location / {
        proxy_pass http://127.0.0.1:7810;
    }
}

# The computers.
server {
    listen 443 ssl;
    listen [::]:443 ssl;
    server_name "~^[0-9a-f]{16}\.connect\.example\.com$";
    ssl_certificate /var/lib/zerux-certificates/$ssl_server_name.pem;
    ssl_certificate_key /var/lib/zerux-certificates/$ssl_server_name.pem;

    add_header Strict-Transport-Security "max-age=31536000" always;
    access_log off;
    client_max_body_size 100m;
    proxy_http_version 1.1;
    proxy_set_header Host $host;
    proxy_set_header Upgrade $http_upgrade;
    proxy_set_header Connection $zerux_connect_upgrade;
    proxy_buffering off;
    proxy_request_buffering off;
    proxy_read_timeout 3600s;
    proxy_send_timeout 3600s;

    location ~ ^/(api/auth/browser-session|oauth/token)$ {
        limit_req zone=zerux_connect burst=20 nodelay;
        limit_req_status 429;
        proxy_pass http://127.0.0.1:7810;
    }
    location / {
        proxy_pass http://127.0.0.1:7810;
    }
}

server {
    listen 80;
    listen [::]:80;
    server_name connect.example.com "~^[0-9a-f]{16}\.connect\.example\.com$";
    location ^~ /.well-known/acme-challenge/ {
        proxy_set_header Host $host;
        proxy_pass http://127.0.0.1:7810;
    }
    location / {
        return 301 https://$host$request_uri;
    }
}
```

```sh
ln -s ../sites-available/zerux-connect /etc/nginx/sites-enabled/zerux-connect
nginx -t && systemctl reload nginx
```

## 5. Sign in

1. In Zerux on the first computer open Settings and choose **Sign in to Zerux Connect** at the bottom of the sidebar. Enter `connect.example.com` and choose **Continue with Google**.
2. Leave **Publish this environment** on, so that your other devices can use this computer, and choose **Continue**.
3. Do the same on the next computer. The two connect by themselves; both are under Settings > Environments.

On the iPhone, `scripts/mobile.sh` installs the app (see the README). Open Settings > Account there, enter the same address and choose **Sign in with Google**. Your computers connect by themselves, and their projects and threads appear together.

**Zerux Connect** in Settings > Sharing & access decides whether your other devices may use this computer. To take one out of the account, choose your picture at the bottom of the settings, then **Manage account**, and **Deregister** beside it: it is signed out and loses its access at once.

To leave the address out of the sign-in, build Zerux with it: put `ZERUX_CONNECT_URL=https://connect.example.com` into `.build.env` at the root of the repository, which `scripts/mobile.sh` reads; for the desktop app, set the variable when you build it.

## When something does not work

- **The phone says that it cannot reach the computer**: Zerux is closed there, the computer sleeps, or it is not published. The app tries again by itself.
- **Google says `redirect_uri_mismatch`**: the address of step 2 is not among the client's redirect URIs. A change there can take some minutes.
- **A computer stays "Not published" although it is published**: it has no address yet. See `journalctl -u zerux-connect`. Port 80 of the computer's name has to reach the service.
- **Every computer of the account is lost**: on the server run `DATA_DIR=/var/lib/zerux-connect runuser -u zerux-connect -- zerux-connect forget you@gmail.com`, then `systemctl restart zerux-connect`, which also ends open connections. Sign in again on each.
