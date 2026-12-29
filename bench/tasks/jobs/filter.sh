set -eu
cd "$1"
for i in 1 2 3 4 5; do
  if test -s job.exit; then
    cat job.exit
    awk '/^ERROR:/ { if (++n <= 3) print NR, $0 } END {print (n > 3 ? "more" : "done")}' job.log
    exit
  fi
  sleep 1
done
exit 2
