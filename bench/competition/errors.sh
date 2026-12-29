count=0
while IFS= read -r line; do
    if [[ $line == 'ERROR '* ]]; then ((count+=1)); fi
done < build.log || exit 1
echo "$count"
