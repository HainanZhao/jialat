total=0
while IFS= read -r ms; do
    if ((ms > 100)); then ((total+=ms-100)); fi
done < times.txt || exit 1
echo "$total"
