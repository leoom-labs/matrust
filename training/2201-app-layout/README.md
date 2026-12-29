# Lay out an app

Arrange a window with a button, a label and a plot.

[Watch the video](https://matrust.dev/course/2201-app-layout/) (1:24)

## Files

You begin with an empty folder. [finish](finish/) shows what you have at the end.

## Steps

1. **A window that anyone can use**

   So far, every look at a drive of the rover needed a script. With a small dashboard, anyone could do it. App Designer builds such windows. This one is ours, still empty.

2. **Divide the window into rows and columns**

   Its parts sit in a grid, a table without visible lines. Plus Row adds one at a time, until there are eight. Then the same for four columns. The cells grow with the window.

3. **Put a button into the first cell**

   Every part is called a component. Pick Button in the list, then click the cell where it should go.

4. **The text is for people, the name for code**

   On the right are its properties, the things you can change. Text is what people read. The name is for our code, so call it LoadButton.

5. **Add a label for the file**

   A label only shows text, nobody can press it. This one will tell us which drive is open. For now, there's none.

6. **Give the plot most of the room**

   Axes are the area where a plot is drawn, and ours gets a name too. Two, colon, seven means from row two to row seven, and one to four takes all columns. The last row stays free for a slider.

7. **Name the app and save it**

   The app needs a name as well, and a title for its window. Its file must carry the same name, so I save it as dashboard too, in the folder of the project.

8. **Every part has its place and its name**

   Nothing happens yet when you press the button. But every part has a clear name, and the code can ask for it.
