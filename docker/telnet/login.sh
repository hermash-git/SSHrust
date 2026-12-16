#!/bin/bash
# Faux « login » du serveur Telnet de test (étape 24) : test / sshrust-test, puis bash.
# Outil de TEST seulement : identifiants jetables, à n'écouter que sur 127.0.0.1.
# Comme le vrai `login`, l'écho est coupé AVANT l'invite du mot de passe (sinon un mot de
# passe envoyé dès l'invite par une action à la connexion serait affiché).
printf 'telnet-test login: '
read -r user
stty -echo; printf 'Password: '
read -r pass; stty echo; printf '\r\n'
if [ "$user" = test ] && [ "$pass" = sshrust-test ]; then
  case "$TERM" in ""|dumb) export TERM=xterm-256color;; esac
  cd "$HOME" && exec bash --norc -i
fi
echo 'Login incorrect'
exit 1
