"""Run as root over SSH: python3 -I - <try|confirm> <VPS IPv4> <attempt UUID>.

Pins a Vultr server's DHCP IPv4 as a static Netplan configuration, so the server keeps its network
when Vultr's DHCP server stops answering, across a reboot too. `try` applies the settings from
/run for two minutes; `confirm`, sent over a NEW SSH login, verifies them and saves them to /etc.
A trial nobody confirms is undone by a systemd timer, with no SSH needed.

The saved settings belong to this instance: a server deployed from a snapshot of it gets another
address, and would boot with no network. `confirm` therefore leaves a cloud-init per-instance
script that removes them once on every new instance, and `try` declines without cloud-init.
"""
import fcntl
import ipaddress
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import uuid


# The same names Moonbot's own server setup uses: either tool sees the other's settings and leaves
# the network alone.
runtime = Path('/run/netplan/99-moonbot-vultr.yaml')
saved = Path('/etc/netplan') / runtime.name
lock = '/run/moonbot-vultr.lock'
# cloud-init runs the scripts in this folder once per instance, on its first boot.
guard = Path('/var/lib/cloud/scripts/per-instance/moonterminal-vultr-ipv4')
GUARD = f"""#!/bin/sh
# Written by MoonTerminal beside the static IPv4 in {saved}. That address belongs to the
# instance it was set up on. cloud-init runs this once on every new instance, so a server
# deployed from a snapshot of that one goes back to DHCP instead of booting with no network.
if [ -e {saved} ]; then rm -f -- {saved} && netplan apply; fi
"""


def output(*args):
    return subprocess.check_output(args, text=True, timeout=12).strip()


def metadata(field):
    return output('curl', '-q', '--noproxy', '*', '-fsS', '--max-time', '3',
                  'http://169.254.169.254/v1/interfaces/0/' + field)


def publish(path, text):
    # Netplan must never see an incomplete file. A pre-existing configuration wins.
    with tempfile.NamedTemporaryFile(mode='w', dir=path.parent) as f:
        f.write(text)
        f.flush()
        os.link(f.name, path)


def install_guard():
    # Replaces a guard an earlier, unconfirmed attempt may have left: it says the same.
    with tempfile.NamedTemporaryFile(mode='w', dir=guard.parent, delete=False) as f:
        f.write(GUARD)
    os.chmod(f.name, 0o755)
    os.replace(f.name, guard)


def cloud_init_ran():
    # The guard is only safe once cloud-init has run this instance's per-instance scripts: before
    # that (a first boot still in progress) it would run here and drop the address just saved, and
    # with cloud-init off it would never run on a clone.
    try:
        status = subprocess.run(['cloud-init', 'status'], capture_output=True, text=True,
                                timeout=12).stdout
    except (OSError, subprocess.SubprocessError):
        return False
    ran = Path('/var/lib/cloud/instance/sem/config_scripts_per_instance')
    return 'status: done' in status.split('\n') and ran.exists() and guard.parent.is_dir()


def interface(host, source):
    table = json.loads(output('ip', '-j', '-4', 'route', 'show'))
    defaults = [r for r in table if r['dst'] == 'default']
    if len(defaults) != 1 or defaults[0].get('protocol') != source:
        raise ValueError('expected one ' + source + ' default route')
    dev = defaults[0]['dev']
    gateway = defaults[0]['gateway']
    state = json.loads(output('networkctl', 'status', '--json=short', dev))
    if state.get('NetworkFile') != f'/run/systemd/network/10-netplan-{dev}.network':
        raise ValueError('the primary interface is not managed by Netplan and networkd')
    origin = 'DHCPv4' if source == 'dhcp' else 'static'
    addresses = [a for a in state['Addresses'] if a['Family'] == 2]
    if len(addresses) != 1 or addresses[0]['ConfigSource'] != origin:
        raise ValueError('expected one ' + origin + ' IPv4 address')
    addr = addresses[0]
    if str(ipaddress.IPv4Address(bytes(addr['Address']))) != host:
        raise ValueError('the SSH address differs from the primary IPv4 address')
    dns = [str(ipaddress.IPv4Address(bytes(d['Address']))) for d in state['DNS']
           if d['Family'] == 2 and d['ConfigSource'] == origin]
    if not dns:
        raise ValueError('no ' + origin + ' IPv4 DNS server')
    address = ipaddress.IPv4Interface(f"{host}/{addr['PrefixLength']}")
    if ipaddress.IPv4Address(gateway) not in address.network:
        raise ValueError('off-link gateway')
    # Retain and verify the DHCP routes, including the route back to Vultr metadata.
    routes = []
    for item in table:
        if item.get('dev') != dev or item.get('protocol') != source:
            continue
        if item.get('scope') == 'link' and ipaddress.IPv4Address(item['dst']) in address.network:
            continue
        if item.get('gateway') != gateway:
            raise ValueError('unexpected gateway')
        routes.append({'to': item['dst'], 'via': gateway, 'metric': item.get('metric', 0)})
    routes.sort(key=lambda r: r['to'])
    change = {'dhcp4': False, 'addresses': [str(address)], 'nameservers': {'addresses': dns}, 'routes': routes}
    return dev, address, gateway, change


def candidate(host):
    import yaml

    dev, address, gateway, change = interface(host, 'dhcp')
    config = yaml.safe_load(output('netplan', 'get'))['network']
    if set(config) - {'version', 'renderer', 'ethernets'} or list(config['ethernets']) != [dev]:
        raise ValueError('custom network configuration')
    nic = config['ethernets'][dev]
    if not nic.get('dhcp4') or set(nic) - {'match', 'set-name', 'renderer', 'dhcp4', 'dhcp6', 'optional'}:
        raise ValueError('custom interface settings')
    mac = Path('/sys/class/net', dev, 'address').read_text().strip()
    if metadata('network-type') != 'public' or metadata('mac').lower() != mac:
        raise ValueError('Vultr public interface mismatch')
    assigned = ipaddress.IPv4Interface(metadata('ipv4/address') + '/' + metadata('ipv4/netmask'))
    if assigned != address or metadata('ipv4/gateway') != gateway:
        raise ValueError('Vultr address, netmask or gateway mismatch')
    return {'network': {'version': 2, 'ethernets': {dev: change}}}


def start(host, tag):
    if runtime.exists():
        sys.exit('Another Vultr IPv4 trial is pending. Retry in two minutes.')
    if saved.exists():
        return 'Vultr IPv4 settings already exist. Network unchanged.'
    if any(runtime.parent.glob('*.yaml')):
        return 'Static IPv4 skipped. Temporary Netplan settings are present.'
    if not cloud_init_ran():
        return ('Static IPv4 skipped. Network unchanged. cloud-init is off or has not finished '
                "this server's first boot, so it could not undo the address on a server deployed "
                'from a snapshot of this one.')
    if output('systemctl', 'list-units', 'moonbot@*.service', '--state=active,activating', '--no-legend', '--plain'):
        return 'Static IPv4 skipped to avoid disconnecting a running MoonBot core.'
    try:
        config = candidate(host)
    except (ImportError, KeyError, ValueError, OSError, subprocess.SubprocessError) as e:
        return 'Static IPv4 skipped. Network unchanged. ' + str(e)

    # OnActiveSec restarts on daemon-reload (including Netplan's own). Keep the original deadline.
    runtime.parent.mkdir(exist_ok=True)
    rollback = f'if grep -qsxF "{tag}" {runtime}; then rm -- {runtime}; netplan apply; fi'
    subprocess.run(['systemd-run', '--quiet', '--collect', f'--on-boot={int(time.monotonic()) + 120}s',
                    '--timer-property=AccuracySec=1s', 'flock', lock, 'sh', '-ec', rollback], check=True)
    publish(runtime, tag + '\n' + json.dumps(config) + '\n')
    subprocess.run(['netplan', 'apply'], check=True, timeout=45)
    return 'VPS_STATIC_TRIAL'


def confirm(host, tag):
    text = runtime.read_text()
    if not text.startswith(tag + '\n'):
        sys.exit('The Vultr IPv4 trial has changed.')
    dev, _, _, active = interface(host, 'static')
    if active != json.loads(text.split('\n', 1)[1])['network']['ethernets'][dev]:
        sys.exit('The active static IPv4 configuration differs from the trial.')
    output('curl', '-q', '-4fsSI', '--noproxy', '*', '--max-time', '10', 'https://api.moonbot.pro/files/linux/MoonBot.zip')
    # The guard goes first: saved settings never exist without the script that undoes them on a
    # cloned instance.
    install_guard()
    # Same basename: Netplan sees exactly one copy while moving from /run to /etc.
    publish(saved, text)
    runtime.unlink()
    return 'VPS_STATIC_SAVED'


def main(action, host, attempt):
    tag = '# MoonBot ' + uuid.UUID(attempt).hex
    if action == 'try':
        vendor = Path('/sys/class/dmi/id/sys_vendor')
        if not vendor.is_file() or vendor.read_text().strip() != 'Vultr':
            return 'Static IPv4 skipped. Only Vultr is supported.'
    with open(lock, 'a') as guard_lock:
        fcntl.flock(guard_lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        return {'try': start, 'confirm': confirm}[action](host, tag)


if __name__ == '__main__':
    print(main(*sys.argv[1:]))
