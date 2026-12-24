#!/bin/sh
# Runs inside the throwaway container of run.sh: Postfix with submission (STARTTLS, 587), smtps
# (implicit TLS, 465), SASL sign-in as flowgrid / $PASSWORD, and a certificate from its own CA.
# Mail to dev@flowgrid.test lands in /var/mail/dev.
set -eu
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq
echo 'postfix postfix/main_mailer_type string Internet Site' | debconf-set-selections
echo 'postfix postfix/mailname string flowgrid.test' | debconf-set-selections
apt-get install -y -qq postfix libsasl2-modules sasl2-bin openssl >/dev/null

mkdir -p /certs
cd /certs
openssl req -x509 -newkey rsa:2048 -nodes -days 2 -keyout ca.key -out ca.pem -subj '/CN=Flowgrid test CA' \
  -addext 'keyUsage=critical,keyCertSign' 2>/dev/null
openssl req -newkey rsa:2048 -nodes -keyout key.pem -out csr.pem -subj '/CN=localhost' 2>/dev/null
printf 'subjectAltName=DNS:localhost\nextendedKeyUsage=serverAuth\nbasicConstraints=CA:FALSE\n' >ext
openssl x509 -req -in csr.pem -CA ca.pem -CAkey ca.key -CAcreateserial -days 2 -extfile ext -out cert.pem 2>/dev/null

useradd -m dev
postconf -e myhostname=flowgrid.test 'mydestination=flowgrid.test, localhost' inet_protocols=ipv4 \
  smtpd_tls_cert_file=/certs/cert.pem smtpd_tls_key_file=/certs/key.pem smtpd_tls_auth_only=yes \
  smtpd_sasl_auth_enable=yes smtpd_sasl_local_domain=flowgrid.test \
  'smtpd_relay_restrictions=permit_sasl_authenticated,reject' maillog_file=/dev/stdout
printf 'pwcheck_method: auxprop\nauxprop_plugin: sasldb\nmech_list: PLAIN LOGIN\n' >/etc/postfix/sasl/smtpd.conf
echo "$PASSWORD" | saslpasswd2 -p -c -u flowgrid.test flowgrid
chown root:postfix /etc/sasldb2
chmod 640 /etc/sasldb2
# No chroot: the services then read /etc/sasldb2 where it is.
postconf -F '*/*/chroot=n'
postconf -M 'submission/inet=submission inet n - n - - smtpd'
postconf -P 'submission/inet/smtpd_tls_security_level=encrypt'
postconf -M 'smtps/inet=smtps inet n - n - - smtpd'
postconf -P 'smtps/inet/smtpd_tls_wrappermode=yes' 'smtps/inet/smtpd_tls_security_level=encrypt'
newaliases
exec postfix start-fg
