#!/bin/sh
# Recette isolée : systemd ne gère que les services du conteneur éphémère.
set -eu
cd "$(dirname "$0")/../.."
docker build -t apex-maint-recette -f packaging/linux/recette.Dockerfile packaging/linux
container=$(docker run -d --privileged --tmpfs /run --tmpfs /tmp -v "$(pwd)/dist:/paquets:ro" apex-maint-recette)
trap 'docker rm -f "$container" >/dev/null' EXIT HUP INT TERM
# Fin du démarrage de systemd avant d'installer (« degraded » est accepté : le conteneur n'a pas
# tous les services d'une machine).
for attempt in $(seq 1 60); do
  state=$(docker exec "$container" systemctl is-system-running 2>/dev/null || true)
  case "$state" in running | degraded) break ;; esac
  sleep 1
done
# Tous les fichiers web du dépôt doivent être dans le paquet et servis par le moteur.
fichiers_web=$(cd static && find . -type f | sed 's|^\./||' | sort)
docker exec -e FICHIERS_WEB="$fichiers_web" "$container" sh -ec '
  apt-get install -y /paquets/*.deb
  for fichier in $FICHIERS_WEB; do test -f "/usr/share/apex-maint/static/$fichier"; done
  for doc in INSTALLATION.md ADMINISTRATION.md IMPORT-ET-IA.md MISE-EN-PRODUCTION.md demo/donnees-demo.json; do
    test -f "/usr/share/doc/apex-maint/$doc"
  done
  apex-maint config init --port 18110
  # Variables facultatives du service (connecteur IA).
  install -m600 /dev/null /etc/apex-maint/environment
  echo "APEX_MAINT_LLM_ALLOW_PRIVATE_NETWORKS=127.0.0.1" > /etc/apex-maint/environment
  systemctl start apex-maint
  for attempt in $(seq 1 60); do
    if curl --fail http://127.0.0.1:18110/api/health; then break; fi
    sleep 1
  done
  curl --fail http://127.0.0.1:18110/api/health
  for fichier in $FICHIERS_WEB; do
    curl --fail --silent --output /dev/null "http://127.0.0.1:18110/$fichier"
  done
  pid=$(systemctl show -p MainPID --value apex-maint)
  tr "\0" "\n" < "/proc/$pid/environ" | grep -qx "APEX_MAINT_LLM_ALLOW_PRIVATE_NETWORKS=127.0.0.1"
  # Sauvegarde à chaud sous le compte du service, avec la clé secrète et un mot de passe.
  printf "recette-seulement" | runuser -u apex-maint -- apex-maint backup \
    --config /etc/apex-maint/apex-maint.toml --with-secret-key --password-file -
  test "$(stat -c %a /var/lib/apex-maint/backups/*-manuel-*.zip)" = 600
  apt-get remove -y apex-maint
  test -f /var/lib/apex-maint/apex-maint.db
  apt-get purge -y apex-maint
  test ! -d /var/lib/apex-maint
'
