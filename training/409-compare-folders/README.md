# Compare folders and MAT files

See what has changed between a project and its backup.

[Watch the video](https://matrust.dev/course/409-compare-folders/) (1:12)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **What has changed since the backup?**

   Before I cleaned the data of the long drive, I made a copy of the project. It's in the folder called backup. Now I'd like to know what is different today.

2. **A folder on each side**

   In the Comparison Tool the backup goes on the left. On the right a single dot is enough, it stands for the current folder. Press Compare.

3. **Read the list of files**

   Every file gets a status. The raw data is unchanged, as it should be. distance.m says Inserted, so it's new since the backup. And drive.mat has changed.

4. **A double click opens the file**

   Double click it to look inside. A MAT file isn't text, so it's compared variable by variable.

5. **Eight values are different**

   The slope has been added. The current is marked as changed, so let's click it. Eight values differ, by up to 42 amps. Those are the spikes we took out, and nothing else was touched.

6. **Back to the list**

   Back to folders brings us to the list again. Save text report writes it to a file, for example next to the backup.

7. **A note for later**

   The report is plain text, so you can mail it or keep it with the project. In a few months it still tells you which files have changed.
