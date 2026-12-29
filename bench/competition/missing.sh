count=0
while IFS= read -r file; do
    if [[ ! -e $file ]]; then ((count+=1)); fi
done < manifest.txt || exit 1
echo "$count"
