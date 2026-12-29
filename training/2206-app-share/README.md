# Save the app as a file

Check your app, pass it on and start it with one word.

[Watch the video](https://matrust.dev/course/2206-app-share/) (1:19)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Ready for other people?**

   On my computer, the dashboard does what I want. Before somebody else gets it, I'll look for the things that could go wrong.

2. **Let App Designer check the parts**

   One problem is listed here. I had tried a second button and deleted it again, but its callback is still there. Remove deletes that as well, and the list is empty.

3. **What if someone picks the wrong file?**

   A file with a filter holds no speed, so the app would stop with an error. isfield checks first whether the four names are there, and uialert says in plain words what's wrong.

4. **The whole app is one file**

   The app is ready. Save writes the layout and the code into dashboard.m, and the line below says where it is. Pass on the files it calls as well: the filter function, its two filters, the shaking and the drive.

5. **Start it like any other function**

   To use the app, nobody needs App Designer. Type its name in the Command Window. The Workspace is empty, so no old variable helps it along.

6. **Make the mistake on purpose**

   Now I press the button and choose the notch filter. That file holds the numbers of a filter, and no drive at all.

7. **The app explains it and goes on**

   Nothing breaks. The message says what's wrong. I press OK, and the old drive with its curve is still there. That's a dashboard I'd hand to anyone.
