set -eu
cd "$1"
for i in 1 2 3 4 5; do
  if test -s job.exit; then
    cat job.exit
    tail -n 50 job.log
    exit
  fi
  sleep 1
done
exit 2
