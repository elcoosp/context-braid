# The Drop Relay on a plain VM (M138 T3) — provider-neutral Terraform.
# The binary is provisioned by the user_data script; the secret and the
# read key come from Terraform variables (mark them sensitive).
variable "relay_secret_hex" {
  type      = string
  sensitive = true
}

variable "relay_read_key" {
  type      = string
  sensitive = true
}

variable "instance_size" {
  type    = string
  default = "s-1vcpu-1gb"
}

# Any provider works; the shape below is the DigitalOcean one.
terraform {
  required_providers {
    digitalocean = {
      source  = "digitalocean/digitalocean"
      version = "~> 2.0"
    }
  }
}

resource "digitalocean_droplet" "braid_relay" {
  name   = "braid-relay"
  region = "ams3"
  size   = var.instance_size
  image  = "debian-12"

  user_data = <<-EOF
    #!/bin/bash
    set -euo pipefail
    install -d -m 0700 /var/lib/braid-relay /etc/braid-relay
    printf '%s' '${var.relay_secret_hex}' > /etc/braid-relay/secret.hex
    printf '%s' '${var.relay_read_key}' > /etc/braid-relay/read-key.txt
    chmod 0600 /etc/braid-relay/secret.hex /etc/braid-relay/read-key.txt
    install -m 0644 /opt/braid-relay/systemd/braid-relay.service /etc/systemd/system/
    systemctl daemon-reload && systemctl enable --now braid-relay
  EOF
}
