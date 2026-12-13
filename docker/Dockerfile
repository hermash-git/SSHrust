# Image de test = image fixée + script d'initialisation des tunnels. Le script est copié dans
# l'image (et non monté) parce que les images linuxserver ignorent les scripts de
# /custom-cont-init.d qui n'appartiennent pas à root.
FROM lscr.io/linuxserver/openssh-server:10.3_p1-r2-ls243@sha256:161e0b670b31d9539ca1718bc5943e981779331b4e1c9d32e8929d7652a1f22f
COPY --chown=root:root --chmod=755 cont-init/50-tunnels /custom-cont-init.d/50-tunnels
