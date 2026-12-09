# OpenDrop in Nekoland

OpenDrop is seemoo-lab's open implementation of the AirDrop protocol in Python. KoukeDrop's engine,
`shell/koukedrop-engine.py`, imports it as a library: its browser, its client's requests and its
server, with the server's Ask and Upload answers replaced so that a person accepts or declines each
transfer and its progress is reported. `install.sh` installs it with its dependencies into a
virtual environment, `/usr/local/lib/nekoland/koukedrop`.

- Source: https://github.com/seemoo-lab/opendrop at commit `11fe7ba7861093b302bc0637e8cb10adf2d29337`
  (2026-08-17).
- License: GPL-3.0 (`LICENSE`). It runs in its own process beside Nekoland, never linked into it.
- Left out: the CI files.
- Changed: `opendrop/config.py` finds Apple's root certificate beside itself rather than through
  `pkg_resources`, which recent setuptools removed and a virtual environment lacks.
