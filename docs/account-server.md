# Your computers, linked by a Google account

Sign in with the same Google account in Zerux on each of your computers, and they find each other: one click opens the threads and terminals of another one in your window. No pairing link, no open port and no SSH on the computers; each keeps a connection to a small account server open. You run that server yourself, on a machine with a domain.

**What to know first.** HTTPS ends on the server, and the server arranges who connects to whom. Whoever has root there could use Zerux on your computers, terminals included. Use only a server you trust.

The Google account alone opens nothing: after the first computer, each new one shows a number and waits until you approve it on a computer that is in already.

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

1. In Zerux on the first computer open Settings > Devices, enter `connect.example.com` under **Account server** and choose **Sign in with Google**.
2. Do the same on the next computer. It shows a number.
3. On the first computer compare the number and choose **Approve**.
4. Choose **Connect** beside the other computer.

On the iPhone, `scripts/iphone.sh` installs the app (see the README). Enter the same address there, choose **Sign in with Google** and approve the phone on a computer; then tap a computer to open it. To switch, open Settings > Devices in the app, or hold its icon.

**Let my other computers use this one** decides whether the others may open a computer. To take one out, choose **Remove** on any other: it is signed out and loses its access at once.

## When something does not work

- **The phone says that it cannot reach the computer**: Zerux is closed there, the computer sleeps, or it does not let others use it. The app tries again by itself.
- **Google says `redirect_uri_mismatch`**: the address of step 2 is not among the client's redirect URIs. A change there can take some minutes.
- **It stays at "Getting an address for this computer…"**: see `journalctl -u zerux-connect`. Port 80 of the computer's name has to reach the service.
- **No computer is left to approve a new one**: on the server run `DATA_DIR=/var/lib/zerux-connect runuser -u zerux-connect -- zerux-connect forget you@gmail.com`, then sign in again on each. The first one gets in by itself.
