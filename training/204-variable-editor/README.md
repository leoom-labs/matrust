# Edit values like in a spreadsheet

Change cells, paste a block and undo it, then save the numbers.

[Watch the video](https://matrust.dev/course/204-variable-editor/) (1:19)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Two peaks the plan doesn't need**

   This is the plan for the rover's first test drive. It speeds up to 0.7 and then brakes for a cable on the floor. Behind the cable it does that again. A few numbers like these are quick to change by hand.

2. **Double-click the variable**

   Double-click "planned" in the Workspace. The Variable Editor opens it like a spreadsheet, with the time in column 1 and the speed in column 2.

3. **Click a cell and type the new value**

   The first peak is in row 5. Click it, type 0.5 and press Enter. The matrix has changed, you don't have to run anything.

4. **Copy a block, then paste it**

   For the second peak, drag over two cells and press Ctrl+C. Then click the cell where the block should start, and press Ctrl+V.

5. **Ctrl+Z takes it back**

   That was one row too low. The 0.35, where the rover slows down, is gone. Ctrl+Z brings it back. One row higher, Ctrl+V again, and now it fits.

6. **Save the numbers in a MAT file**

   The script plan.m knows nothing about these changes. Run it, and the old numbers are back. So save the matrix in a file of its own, called plan.mat.

7. **The old plan and the new one**

   Draw it on top of the old plan, in red. Column 1 is the time, column 2 is the speed. Both peaks are gone, and the rover rolls over the cable at a steady 0.5.
