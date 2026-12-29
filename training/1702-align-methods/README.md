# Compare ways to align

Test two kinds of movement and find a new crack in the plate.

[Watch the video](https://matrust.dev/course/1702-align-methods/) (1:17)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **A few edges still don't fit**

   We have two photos of one plate from two days. A shift and a turn brought them closer, but some edges still show double.

2. **Why a turn isn't enough**

   On the second day the camera stood a little closer, so everything looks larger. A rigid movement can't change the size, no matter how long it searches.

3. **Allow stretching too**

   Affine may also stretch and slant the photo. Register again, and the list gets a second result.

4. **Compare the two results**

   The correlation tells how alike the photos are, and one would mean the same picture. Affine comes very close to one, while rigid stays near one half.

5. **Look at what is left**

   Difference subtracts one photo from the other. Where they agree, the picture is black. Bolts and edges are gone, and one bright line remains.

6. **A crack that wasn't there before**

   On day one the plate was whole. On day two a crack runs through the paint.

7. **Export the better result**

   Export the affine result, and save its matrix over the old one.

8. **Take the plainest movement that fits**

   More freedom isn't always better, because a very flexible method can also hide a real change. Start with rigid, and add freedom only when the edges ask for it.
