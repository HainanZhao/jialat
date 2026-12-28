import shutil
print(shutil.disk_usage(".").free > 1073741824)
