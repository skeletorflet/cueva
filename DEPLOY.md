# Deploy permanente y gratis (Oracle Cloud Always Free + Tailscale Funnel)

Resultado: `https://cueva.<tu-tailnet>.ts.net/<clave>` online 24/7, sin dominio,
sin abrir puertos, sin tarjeta cobrada.

Arquitectura:

```
celular ──https──> Tailscale Funnel (TLS + relay) ──http──> 127.0.0.1:8080 (docker: cueva)
                                                                    └── ./compartidos (disco de la VM)
```

---

## 1. Crear la VM (una sola vez, ~15 min)

En https://cloud.oracle.com → *Compute → Instances → Create*:

| Campo | Valor |
|---|---|
| Image | Ubuntu 24.04 (o 22.04) |
| Shape | **VM.Standard.A1.Flex** (Ampere ARM, *Always Free*) |
| OCPUs / RAM | 4 OCPU / 24 GB (podés pedir menos: 1 OCPU / 6 GB sobra) |
| Boot volume | 100–200 GB (Always Free permite 200 GB total) |
| SSH key | subí tu `~/.ssh/id_ed25519.pub` |

Si dice *"Out of capacity"* en la región: probá otro *Availability Domain* o
reintentá cada tanto (la capacidad ARM gratis está muy peleada).

> **No abras puertos** en la Security List/NSG más allá de SSH (22).
> Tailscale sale hacia afuera: no hace falta ingresar 8080/443.

Después de crearla, reservá la IP pública (*Reserved public IP*) para que no cambie.

## 2. Instalar Docker y Tailscale en la VM

```bash
ssh ubuntu@<IP>

# Docker
curl -fsSL https://get.docker.com | sudo sh
sudo usermod -aG docker $USER && newgrp docker
sudo systemctl enable --now docker

# Tailscale
curl -fsSL https://tailscale.com/install.sh | sh
sudo tailscale up
```

`tailscale up` te da un link para autorizar la máquina en tu cuenta (plan Free).
Anotá el hostname: `tailscale status` → `https://<nombre>.<tailnet>.ts.net`.

## 3. Subir el proyecto y levantar Cueva

Desde tu PC, en el directorio del proyecto:

```bash
rsync -av --exclude target --exclude compartidos ./ ubuntu@<IP>:~/cueva/
```

En la VM:

```bash
cd ~/cueva
mkdir -p compartidos
# poné tu hostname real de Tailscale acá:
sed -i 's|cueva.CAMBIAR.ts.net|cueva.mi-tailnet.ts.net|' docker-compose.yml
docker compose up -d --build
docker compose logs -f      # te imprime el QR y la clave
```

## 4. Exponerlo con Funnel (HTTPS gratis, sin dominio)

```bash
# requiere HTTPS habilitado en el tailnet (MagicDNS + HTTPS certificates)
sudo tailscale funnel --bg --https=443 http://127.0.0.1:8080
tailscale funnel status
```

Probá desde el celular con datos móviles:
`https://cueva.mi-tailnet.ts.net/<clave>` (la clave está en `compartidos/.key`).

Apagar el túnel: `tailscale funnel off`.
En la VM no hace falta reiniciar nada: Funnel sobrevive reboots.

## 5. Que sobreviva reinicios

- `restart: unless-stopped` en compose ✅
- `sudo systemctl enable --now docker` ✅
- Funnel en modo `--bg` se reconfigura solo al arrancar tailscaled ✅

Verificación rápida:

```bash
sudo reboot
# al volver:
docker compose ps
tailscale funnel status
```

---

## Variables de entorno

| Variable | Default | Para qué |
|---|---|---|
| `PORT` | `8080` | puerto HTTP local |
| `TTL_DAYS` | `7` | **borra los archivos más viejos que N días** (janitor cada 30 min) |
| `CACHE_SECONDS` | `600` | `Cache-Control: max-age`. Tope duro del binario: `604800` (7 días) |
| `PUBLIC_URL` | — | base `https://...` del túnel; es la que sale en el QR y en `/url` |
| `JANITOR_SECS` | `1800` | cada cuánto corre la limpieza |
| `NO_OPEN` | — | puesto a `1` para no intentar abrir navegador |
| `IP` | autodetectada | IP que se anuncia en el QR cuando no usás `PUBLIC_URL` |

## Caché de 7 días, en criollo

Son dos cosas distintas:

1. **Retención (garantía real):** `TTL_DAYS=7` → el archivo se borra solo, y con
   él su miniatura. Es el "no guardes nada más de 7 días".
2. **Cache-Control:** `/f/...` y `/t/...` salen con `public, max-age=604800`.
   Ojo: **Tailscale Funnel no cachea nada** (no hay CDN), así que ese header solo
   afecta al navegador/celular. Para caché real en el borde necesitarías
   Cloudflare delante con tu propio dominio. Con `PUBLIC_URL` seteado el header
   sale `public`; sin él, `private` (modo LAN).

Si al borrar un archivo el celular lo sigue mostrando unos minutos, es el navegador
respetando `max-age`; recargá forzado o bajá `CACHE_SECONDS`.

## Seguridad (importante)

La clave de 16 hex va en la URL y es **la única** protección: quien tenga el link
puede subir y borrar. Con Funnel el endpoint es público en internet.

- Rotar clave: `rm compartidos/.key && docker compose restart` (el QR viejo deja de andar).
- Alternativa privada: `sudo tailscale funnel off` y en su lugar
  `sudo tailscale serve --bg --https=443 http://127.0.0.1:8080` → solo tus dispositivos.
- Podés dejar Funnel prendido solo cuando lo usás; el QR no cambia.

## Troubleshooting

| Síntoma | Causa / fix |
|---|---|
| `docker compose up` no arranca | `docker compose logs`; revisá que `compartidos/` exista y tenga permisos |
| Permiso denegado al escribir en `compartidos` | `sudo chown -R 10001:10001 compartidos` o corré con `user: "10001:10001"` |
| Funnel da 502 | el contenedor escucha en `0.0.0.0:8080`? `curl -I http://127.0.0.1:8080/` en la VM |
| Funnel dice "HTTPS required" | activá HTTPS certificates en la consola de Tailscale (DNS → HTTPS) |
| 404 en la raíz | es a propósito: todo vive bajo `/<clave>` |
| `Out of capacity` al crear la VM | otra Availability Domain / otra región / reintentar |
