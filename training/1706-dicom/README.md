# Open a DICOM series

Load a scan, step through its slices and read its metadata.

[Watch the video](https://matrust.dev/course/1706-dicom/) (1:22)

## Files

This lesson needs no files.

## Steps

1. **A scanner writes its own files**

   The gear box of the rover has become noisy, so it goes into a scanner. Many scanners write DICOM files, a format made for hospitals. We'll try it with sample data first.

2. **Load the sample data**

   The button writes a few files and reads them. The program found three series. A series is a set of pictures taken in one go.

3. **Choose a series**

   We take the one with 20 frames. It's called a phantom, a test object. This one was drawn by the program, nobody was scanned.

4. **Travel through the object**

   Each frame is a slice at another height. Drag the slider, and you travel from one end of the object to the other. The outline has changed from tall to wide.

5. **Set the contrast**

   Level is the grey value in the middle, and Window says how many values fit between black and white. With a narrow window, 400 wide around 1000, the two holes stand out.

6. **Read the metadata**

   Metadata are the facts stored beside the picture. Type slice into the filter, and you see the height of this slice, 47.5 millimetres. Real files also hold names, and this filter finds them before you share a scan.

7. **Export the scan**

   Export puts the slices and their metadata into the Workspace. The 20 slices are one array now, and that's the form a volume needs.
